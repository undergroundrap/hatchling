// the live adapter, end to end over a fake transport, with the typed
// fixtures in src/adapters/live/fixtures.ts. Untrusted rendering goes through
// the real markdown renderer on a minimal DOM.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { LiveAdapter, MAX_DOWNLOAD_CHARS, downloaded } from '../../dist/app/adapters/live/adapter.js';
import { expiryWords } from '../../dist/app/adapters/live/approvals.js';
import { GREETING_MS, LATE_MS, LiveClient, PAUSES_MS, STOOD_MS } from '../../dist/app/adapters/live/client.js';
import { HOSTILE_TEXT, SAMPLE_EVENTS, SAMPLE_RUN, SAMPLE_WELCOME, sampleActivity, sampleEvent, sampleTime } from '../../dist/app/adapters/live/fixtures.js';
import { conforms } from '../../dist/app/adapters/live/protocol/conform.js';
import { decodeResponse, encodeRequest, isUiRequest, isUiResponse } from '../../dist/app/adapters/live/protocol/decode.js';
import { UI_SCHEMA_VERSION } from '../../dist/app/adapters/live/protocol/generated.js';
import { between, clockTime, count, quoted } from '../../dist/app/adapters/live/text.js';
import { stepOutcome, timelineGroups } from '../../dist/app/features/activity/timeline.js';
import { ApprovalReview } from '../../dist/app/features/approvals/review.js';
import { markdown } from '../../dist/app/components/markdown.js';
import { chatWords } from '../../dist/app/features/chat/code-block.js';
import { validThreadCopy } from '../../dist/app/protocol/rules.js';
import { SAID, WITHHELD } from '../../dist/app/adapters/live/chat.js';
import { isLibraryName } from '../../dist/app/session/inbox.js';
// The app shows times on the person's clock; these tests read the fixtures'
// UTC times on a UTC clock, wherever they run.
process.env.TZ = 'UTC';
/** The transport a host would supply: frames are JSON text both ways. */
class FakeTransport {
    sent = [];
    connects = 0;
    closes = 0;
    handlers = [];
    connect(handlers) { this.connects++; this.handlers.push(handlers); }
    send(text) { this.sent.push(JSON.parse(text)); }
    close() { this.closes++; }
    /** The client's waits, on a clock the test moves by hand. */
    waits = [];
    wait(run, ms) {
        const wait = { run, ms, live: true };
        this.waits.push(wait);
        return () => { wait.live = false; };
    }
    /** What this connection waits for longest comes due: the newest of what was kept never came. */
    late() {
        const wait = this.lates().at(-1);
        wait.live = false;
        wait.run();
    }
    /** The bounds on that, still running. */
    lates() { return this.waits.filter(({ live, ms }) => live && ms === LATE_MS); }
    /** Every wait still running comes due. */
    elapse() {
        for (const wait of this.waits.splice(0))
            if (wait.live)
                wait.run();
    }
    get current() { return this.handlers.at(-1); }
    open() { this.current.opened(); }
    deliver(frame) { this.current.received(typeof frame === 'string' ? frame : JSON.stringify(frame)); }
    drop(detail = 'The network went away.') { this.current.closed(detail); }
    last() { return this.sent.at(-1); }
}
const connected = () => {
    const transport = new FakeTransport();
    const adapter = new LiveAdapter(transport, 'test-ui');
    transport.open();
    transport.deliver(SAMPLE_WELCOME);
    return { transport, adapter };
};
const replay = (transport, frames = SAMPLE_EVENTS) => {
    for (const frame of frames)
        transport.deliver(frame);
};
const answer = (transport, request_id, result) => transport.deliver({ type: 'action_result', request_id, result });
const flush = () => new Promise(resolve => setImmediate(resolve));
// The actions the app sent besides what it reads each time it connects: allowed and signed-in sites, schedules, goals, side chats, and usage.
const sentActions = transport => transport.sent.filter(frame => frame.type === 'action' && !['list_schedule_runs', 'list_schedule_notes', 'read_usage', 'read_feed', 'read_model', 'read_setup', 'list_inbox', 'list_waiting', 'list_library', 'list_covered'].includes(frame.action.action) && !(['manage_suggestions', 'manage_grants', 'manage_profiles', 'manage_sign_ins', 'manage_schedule', 'manage_goals', 'manage_memory', 'manage_skills', 'manage_review', 'manage_chats'].includes(frame.action.action) && ['list', 'list_blocked'].includes(frame.action.op.op)) && frame.action.action !== 'list_decisions');
const thread = adapter => adapter.getSnapshot().threads[0];
const lane = (adapter, id) => thread(adapter).lanes.find(item => item.id === id);
const confirmation = (seq, revision, summary = 'Post the sample summary?') => sampleEvent(seq, seq, { kind: 'confirmation', grant_key: null, scopes: ['once'], confirmation_id: 'confirm-1', revision, chat_id: 'main', summary, expires_at: null, digest: `digest-${revision}`, fields: [{ label: 'Operation', value: summary, source: 'broker' }, { label: 'Text', value: 'Sample text.', source: 'agent' }] });
const decidedEvent = (seq, decision, revision = 2) => sampleEvent(seq, seq, { kind: 'confirmation_decided', confirmation_id: 'confirm-1', revision, decision });
// ---- A minimal DOM: enough for h() and markdown(), and nothing that parses HTML.
class FakeNode {
    childNodes = [];
    append(...nodes) { this.childNodes.push(...nodes); }
}
class FakeText extends FakeNode {
    constructor(data) { super(); this.data = data; }
}
class FakeElement extends FakeNode {
    attributes = new Map();
    constructor(tag) { super(); this.tagName = tag; }
    setAttribute(name, value) { this.attributes.set(name, value); }
    addEventListener() { }
}
globalThis.Node = FakeNode;
globalThis.document = { createElement: tag => new FakeElement(tag), createTextNode: data => new FakeText(data), createDocumentFragment: () => new FakeNode() };
const walk = (node, out = { tags: [], text: '', hrefs: [] }) => {
    if (node instanceof FakeText)
        out.text += node.data;
    if (node instanceof FakeElement) {
        out.tags.push(node.tagName);
        if (node.attributes.has('href'))
            out.hrefs.push(node.attributes.get('href'));
    }
    for (const child of node.childNodes)
        walk(child, out);
    return out;
};
/** What the renderer may build from text: formatting, never controls or embeds. */
const FORMATTING = new Set(['div', 'p', 'blockquote', 'strong', 'em', 'code', 'pre', 'ul', 'ol', 'li', 'table', 'thead', 'tbody', 'tr', 'th', 'td', 'h1', 'h2', 'h3']);
test('the handshake says hello, then subscribes from the start, then the connection is ready', () => {
    const transport = new FakeTransport();
    const adapter = new LiveAdapter(transport, 'test-ui');
    assert.equal(transport.connects, 1);
    assert.equal(adapter.chatSession.getSnapshot().connection.kind, 'reconnecting');
    transport.open();
    assert.deepEqual(transport.last(), { type: 'hello', schema_version: UI_SCHEMA_VERSION, client: 'test-ui', side_chats: true });
    transport.deliver(SAMPLE_WELCOME);
    assert.deepEqual(transport.sent[1], { type: 'subscribe', after_seq: null }, 'before anything else is asked, whose answer then says what was missed is in');
    assert.deepEqual(adapter.chatSession.getSnapshot(), { connection: { kind: 'ready', detail: '' }, histories: {} });
    assert.equal(adapter.mode, 'live');
    assert.equal(new LiveAdapter(new FakeTransport()).getSnapshot().mode, 'live');
});
test('version skew or a stranger on the line ends the connection with a sentence a person can act on', () => {
    const cases = [
        [{ ...SAMPLE_WELCOME, schema_version: UI_SCHEMA_VERSION + 1 }, `broker v${UI_SCHEMA_VERSION + 1} needs frontend ≥ v${UI_SCHEMA_VERSION + 1}`],
        [{ type: 'incompatible', frontend: UI_SCHEMA_VERSION, backend: 0, message: 'restart the broker' }, 'restart the broker'],
        [SAMPLE_EVENTS[0], 'before the handshake'],
    ];
    for (const [frame, words] of cases) {
        const transport = new FakeTransport();
        const adapter = new LiveAdapter(transport);
        transport.open();
        transport.deliver(frame);
        const connection = adapter.chatSession.getSnapshot().connection;
        assert.equal(connection.kind, 'unavailable');
        assert.match(connection.detail, new RegExp(words));
        assert.equal(transport.closes, 1);
        assert.equal(transport.sent.length, 1, 'nothing after hello');
        assert.equal(adapter.getSnapshot().messages.length, 0);
    }
});
test('an unreadable frame ends the connection loudly instead of being skipped', () => {
    const bad = [
        'not json',
        JSON.stringify({ type: 'event', seq: 99, ts: sampleTime(1), body: { kind: 'activity', state: 'pending', event: { event: 'subagent_spawned' } } }),
        JSON.stringify({ ...SAMPLE_EVENTS[0], seq: -1 }),
        JSON.stringify(SAMPLE_WELCOME),
    ];
    for (const frame of bad) {
        const { transport, adapter } = connected();
        transport.deliver(frame);
        const connection = adapter.chatSession.getSnapshot().connection;
        assert.equal(connection.kind, 'unavailable', frame);
        assert.match(connection.detail, frame === bad[3] ? /repeated its handshake/ : /cannot read/);
        assert.equal(transport.closes, 1);
        assert.equal(adapter.getSnapshot().messages.length, 0);
    }
});
test('activity: lifecycle narration, subtitles and status from the activity-monitor event contract, without ids or hashes', () => {
    const { transport, adapter } = connected();
    replay(transport, SAMPLE_EVENTS.slice(0, 7));
    let feed = thread(adapter);
    assert.equal(feed.id, SAMPLE_RUN);
    assert.equal(feed.state, 'running');
    assert.equal(adapter.getSnapshot().turn, 'idle', 'the agent status is what the broker reports, never inferred from activity ');
    assert.equal(feed.statusTitle, 'Subagents working');
    assert.equal(feed.subtitle, '4 subagents started · 4 still working');
    assert.equal(feed.summary, '4 subagents are still working.');
    assert.ok(validThreadCopy(feed.name, feed.subtitle, feed.statusTitle));
    assert.deepEqual(feed.lanes.map(item => [item.id, item.parentId, item.name]), [[SAMPLE_RUN, null, 'Main agent'], ['child-a', SAMPLE_RUN, 'Subagent 1'], ['child-b', SAMPLE_RUN, 'Subagent 2'], ['child-c', SAMPLE_RUN, 'Subagent 3'], ['child-d', SAMPLE_RUN, 'Subagent 4']]);
    // A subagent at work is a pending step with no verdict, never an early success.
    assert.deepEqual(feed.lanes.slice(1).map(item => item.rows.length), [0, 0, 0, 0]);
    const [working, waiting] = feed.pendingSteps;
    assert.deepEqual([working.title, working.subtitle, working.laneId], ['Working on its task', '12 of 40 steps used', 'child-a']);
    assert.equal(working.report, 'The latest progress it reported:\n\n> Read 3 of 5 sample files.');
    assert.deepEqual([waiting.subtitle, waiting.report], ['0 of 1 step used', 'No progress has been reported yet.']);
    const dispatch = lane(adapter, SAMPLE_RUN).rows;
    assert.deepEqual(dispatch.map(row => [row.title, row.subtitle, row.status, row.phase]), [
        ['Started subagent 1', 'Gave it a budget of 40 steps and 2 narrowed capabilities', 'success', 'dispatch'],
        ['Started subagent 2', 'Gave it a budget of 1 step and 1 narrowed capability', 'success', 'dispatch'],
        ['Started subagent 3', 'Gave it a budget of 10 steps and 0 narrowed capabilities', 'success', 'dispatch'],
        ['Started subagent 4', 'Gave it a budget of 30 steps and 1 narrowed capability', 'success', 'dispatch'],
    ]);
    replay(transport, SAMPLE_EVENTS.slice(7));
    feed = thread(adapter);
    assert.equal(feed.state, 'completed');
    assert.equal(feed.verdict, null, 'the run\'s own outcome is not in the contract, so none is claimed');
    assert.equal(adapter.getSnapshot().turn, 'idle');
    assert.deepEqual([feed.statusTitle, feed.subtitle, feed.pendingSteps.length], ['Subagents ended', '4 subagents started · all have ended', 0]);
    assert.ok(validThreadCopy(feed.name, feed.subtitle, feed.statusTitle));
    assert.equal(feed.summary, 'Of 4 subagents: 1 finished, 1 finished part of their task, 1 were stopped, 1 failed. The run\'s own outcome is not part of the activity record yet.');
    assert.equal(feed.time, '09:00');
    const ends = feed.lanes.slice(1).map(item => item.rows[0]);
    assert.deepEqual(ends.map(row => [row.title, row.subtitle, row.status, row.outputFailed, row.phase]), [
        ['Finished its task', 'Completed its brief in 31 steps', 'success', false, 'finish'],
        ['Stopped by the main agent', 'Stopped after 1 step', 'interrupted', false, 'finish'],
        ['Used up its step budget', 'Failed after 10 steps', 'failed', true, 'finish'],
        ['Finished part of its task', 'Completed part of its brief in 30 steps', 'partial', false, 'finish'],
    ]);
    assert.equal(ends[0].durationMs, 6000);
    assert.match(ends[1].report, /^The main agent stopped Subagent 2 after 1 step\. Being stopped is not a failure of the subagent\. What it had produced before it stopped was kept\./);
    assert.match(ends[2].report, /failed on its own: used up its step budget\.[^]*> Stopped at the step limit\./);
    for (const row of [...feed.lanes.flatMap(item => item.rows)])
        for (const words of [row.title, row.subtitle, row.report])
            assert.doesNotMatch(words, /child-|aaaa|run-sample|files\.read/, `${row.id} speaks the user's language`);
});
test('the contract\'s edge cases: an unretained spawn, a contradictory second ending, nothing kept, no detail', () => {
    const { transport, adapter } = connected();
    replay(transport, [
        sampleEvent(1, 1, sampleActivity(1, 'pending', { event: 'subagent_progress', child_id: 'late', note: 'Halfway.', steps_spent: 2 })),
        sampleEvent(2, 3, sampleActivity(3, 'interrupted', { event: 'subagent_killed', child_id: 'late', reason: 'Enough.', partial_result_hash: null, steps_spent: 2 })),
        sampleEvent(3, 4, sampleActivity(4, 'success', { event: 'subagent_finished', child_id: 'late', result_hash: 'b'.repeat(64), steps_spent: 3, verdict: 'ok' })),
        sampleEvent(4, 5, sampleActivity(5, 'pending', { event: 'subagent_progress', child_id: 'late', note: 'Too late.', steps_spent: 4 })),
        sampleEvent(5, 6, sampleActivity(6, 'failed', { event: 'subagent_failed', child_id: 'other', failure: 'timeout', detail: ' ', steps_spent: 0 })),
        sampleEvent(6, 7, sampleActivity(7, 'failed', { event: 'subagent_failed', child_id: 'third', failure: 'cell_failed', detail: 'Exited.', steps_spent: 1 })),
    ]);
    const feed = thread(adapter);
    assert.equal(lane(adapter, SAMPLE_RUN).rows.length, 0, 'no spawn, no dispatch row');
    const [late, other, third] = feed.lanes.slice(1).map(item => item.rows[0]);
    assert.equal(late.status, 'interrupted', 'the first ending stands');
    assert.equal(late.subtitle, 'Stopped after 2 steps');
    assert.equal(late.durationMs, null);
    assert.match(late.report, /It had produced nothing when it stopped\./);
    assert.equal(other.title, 'Ran out of time');
    assert.doesNotMatch(other.report, /What it reported/);
    assert.equal(third.title, 'Its sandbox stopped working');
    // A spawn that was not retained: the pending step still says what it can.
    const fresh = connected();
    fresh.transport.deliver(sampleEvent(1, 1, sampleActivity(1, 'pending', { event: 'subagent_progress', child_id: 'late', note: 'Halfway.', steps_spent: 2 })));
    assert.equal(thread(fresh.adapter).pendingSteps[0].subtitle, '2 steps used');
    // A second run is a second thread, newest first.
    fresh.transport.deliver(sampleEvent(2, 2, { kind: 'activity', state: 'pending', event: { event: 'subagent_progress', child_id: 'x', note: 'n', steps_spent: 1, event_id: 'e', run_id: 'run-sample-2', ts: sampleTime(2) } }));
    assert.deepEqual(fresh.adapter.getSnapshot().threads.map(item => item.id), ['run-sample-2', SAMPLE_RUN]);
});
test('activity: each thing asked in the chat is a task, answered by the agent\'s next reply; the app\'s own clicks are not activity', () => {
    const { transport, adapter } = connected();
    const chat = (seq, author, id, text, chat_id = 'local') => sampleEvent(seq, seq, { kind: 'chat_message', chat_id, message_id: id, author, text });
    const ownClick = seq => sampleEvent(seq, seq, { kind: 'activity', state: 'success', event: { event: 'api_call', event_id: `api-${seq}`, run_id: 'api', ts: sampleTime(seq), caller: 'ui, uid 1000', capabilities: ['channel-send:local'], request: 'send_message', outcome: 'served' } });
    const long = 'Give me three short ideas for a relaxing Sunday, and make each one something I can do at home.';
    replay(transport, [
        chat(1, 'agent', 'm0', 'A scheduled reminder, with nothing asked.'),
        ownClick(2),
        chat(3, 'user', 'm1', long),
        chat(4, 'agent', 'm2', 'Sure. Here are three:\n1. Read in the sun.'),
        chat(5, 'user', 'm3', 'And one more?'),
        chat(6, 'user', 'm1', 'a replay of the first ask'),
        chat(7, 'user', 's1', 'in a side chat', 'side-1'),
        ownClick(8),
    ]);
    const threads = adapter.getSnapshot().threads;
    assert.deepEqual(threads.map(thread => thread.id), ['m3', 'm1'], 'newest first; no thread for the app\'s clicks, a chat that isn\'t listed or a replay');
    const [waiting, answered] = threads;
    assert.deepEqual([answered.name, answered.subtitle, answered.state, answered.statusTitle, answered.chatId], ['Give me three short ideas for a relaxing…', 'Sure. Here are three:', 'completed', 'Answered', 'main']);
    assert.equal(answered.lanes[0].rows[0].report, 'The agent answered:\n\n> Sure. Here are three:\n> 1. Read in the sun.', 'the answer is quoted as untrusted text');
    assert.equal(answered.time, '09:00');
    assert.deepEqual([waiting.name, waiting.subtitle, waiting.state, waiting.lanes[0].rows.length, waiting.endedAt], ['And one more?', 'The agent is working on it.', 'running', 0, null]);
    assert.ok(validThreadCopy(answered.name, answered.subtitle, answered.statusTitle));
    // The next reply answers the waiting task; a reply after it answers nothing.
    replay(transport, [chat(9, 'agent', 'm4', 'A walk.'), chat(10, 'agent', 'm5', 'Unasked.')]);
    const [now] = adapter.getSnapshot().threads;
    assert.deepEqual([now.id, now.subtitle, now.state], ['m3', 'The agent answered: A walk.', 'completed']);
    assert.ok(validThreadCopy(now.name, now.subtitle, now.statusTitle));
    assert.ok(validThreadCopy(waiting.name, waiting.subtitle, waiting.statusTitle));
    assert.equal(adapter.getSnapshot().threads.length, 2);
    replay(transport, [chat(11, 'user', 'm6', 'Plan my week'), chat(12, 'agent', 'm7', 'Monday: rest, Tuesday: write, Wednesday: call Sam, Thursday: shop, Friday: run.'), chat(13, 'user', 'm8', 'Thanks'), chat(14, 'agent', 'm9', 'You are very welcome.')]);
    const [thanks, plan] = adapter.getSnapshot().threads;
    assert.equal(plan.subtitle, 'Monday: rest, Tuesday: write, Wednesday: call Sam, Thursday: shop, Friday:…');
    assert.equal(thanks.subtitle, 'You are very welcome.', 'four words are enough');
    for (const thread of [plan, thanks])
        assert.ok(validThreadCopy(thread.name, thread.subtitle, thread.statusTitle), thread.subtitle);
});
test('a waiting task says the step its run last started, as the broker said it; a step with no task waiting is nobody\'s', () => {
    const { transport, adapter } = connected();
    const chat = (seq, author, id, text) => sampleEvent(seq, seq, { kind: 'chat_message', chat_id: 'local', message_id: id, author, text });
    const step = (seq, ...tool) => sampleEvent(seq, seq, { kind: 'agent_step', ...(tool.length ? { tool: tool[0] } : {}) });
    const title = () => adapter.getSnapshot().threads[0].statusTitle;
    // With no task waiting, a step is nobody's: no thread, and nothing breaks.
    replay(transport, [step(1, 'room')]);
    assert.equal(adapter.getSnapshot().threads.length, 0);
    replay(transport, [chat(2, 'user', 'm1', 'What is in notes.txt?')]);
    assert.equal(title(), 'Working on it', 'until the broker says what');
    // No tool named, or none: the run waits for its model.
    replay(transport, [step(3)]);
    assert.equal(title(), 'Thinking');
    replay(transport, [step(4, 'room')]);
    assert.equal(title(), 'Using its computer');
    replay(transport, [step(5, null)]);
    assert.equal(title(), 'Thinking');
    // A model its server on this machine is still loading is said by name (#775), until a step says otherwise.
    replay(transport, [sampleEvent(6, 6, { kind: 'agent_step', tool: null, loading: 'gemma4:12b' })]);
    assert.equal(title(), 'Loading gemma4:12b');
    assert.ok(validThreadCopy('A task', 'The agent is working on it.', title()));
    replay(transport, [sampleEvent(7, 7, { kind: 'agent_step', tool: null, tokens: 2140 })]);
    assert.equal(title(), 'Thinking');
    assert.equal(adapter.usage.written('main'), 2140, 'what the model has written so far');
    assert.equal(adapter.usage.written('side-1'), null);
    // The model's step, by the broker's time: what the chat counts a quiet model from (#872).
    assert.equal(adapter.usage.waitingSince('main'), sampleTime(7));
    // A streamed reply's estimate (WO-064): the count so far, and the wait from its latest event.
    replay(transport, [sampleEvent(8, 8, { kind: 'agent_step', tool: null, tokens: 2190, estimated: true })]);
    assert.equal(title(), 'Thinking');
    assert.deepEqual([adapter.usage.written('main'), adapter.usage.waitingSince('main')], [2190, sampleTime(8)]);
    const waiting = adapter.getSnapshot().threads[0];
    assert.deepEqual([waiting.state, waiting.subtitle, waiting.startedAt, waiting.chatId], ['running', 'The agent is working on it.', sampleTime(2), 'main'], 'the task began when it was asked, whatever its step');
    assert.ok(validThreadCopy(waiting.name, waiting.subtitle, waiting.statusTitle));
    // Each tool the broker names is said in words of its own, as it is used.
    const schema = JSON.parse(readFileSync(new URL('../../protocol/schema.json', import.meta.url), 'utf8'));
    const tools = schema.$defs.ToolUse.oneOf.map(option => option.const);
    assert.equal(tools.length, 22);
    const said = tools.map((tool, index) => {
        replay(transport, [step(9 + index, tool)]);
        return title();
    });
    assert.equal(new Set(said).size, tools.length, 'no two tools read alike');
    for (const words of said) {
        assert.ok(!['Working on it', 'Thinking', 'Answered'].includes(words), words);
        assert.ok(validThreadCopy('A task', 'The agent is working on it.', words), words);
    }
    assert.equal(said[tools.indexOf('memory_recall')], 'Recalling your memory');
    // A server with too many requests is said as that (#1066), until the run asks again.
    replay(transport, [sampleEvent(35, 35, { kind: 'agent_step', tool: null, tokens: 2200, busy: true })]);
    assert.equal(title(), 'Model busy, waiting');
    assert.ok(validThreadCopy('A task', 'The agent is working on it.', title()));
    assert.deepEqual([adapter.usage.written('main'), adapter.usage.waitingSince('main')], [2200, null]);
    replay(transport, [sampleEvent(36, 36, { kind: 'agent_step', tool: null, tokens: 2200 })]);
    assert.equal(title(), 'Thinking');
    // The answer ends it, and a step after the answer is nobody's.
    replay(transport, [chat(40, 'agent', 'm2', 'It says hello.')]);
    assert.equal(title(), 'Answered');
    replay(transport, [step(41, 'room')]);
    assert.equal(title(), 'Answered');
    assert.equal(adapter.getSnapshot().threads.length, 1);
});
test('an answer is the oldest waiting task\'s, and the messages its run took into it are no tasks of their own', () => {
    const { transport, adapter } = connected();
    const chat = (seq, author, id, text) => sampleEvent(seq, seq, { kind: 'chat_message', chat_id: 'local', message_id: id, author, text });
    const joined = (seq, count, second = seq) => sampleEvent(seq, second, { kind: 'messages_joined', count });
    const step = (seq, tool) => sampleEvent(seq, seq, { kind: 'agent_step', tool });
    const threads = () => adapter.getSnapshot().threads.map(thread => [thread.id, thread.state, thread.statusTitle]);
    // With no task waiting there is nothing to take, and nothing breaks.
    replay(transport, [joined(1, 2)]);
    assert.equal(adapter.getSnapshot().threads.length, 0);
    replay(transport, [chat(2, 'user', 'm1', 'Sort my notes')]);
    // One waiting and none behind it: nothing joins it.
    const before = adapter.getSnapshot().threads[0].time;
    replay(transport, [joined(3, 1, 600)]);
    assert.deepEqual(threads(), [['m1', 'running', 'Working on it']]);
    assert.equal(adapter.getSnapshot().threads[0].time, before, 'nothing was taken, so nothing happened to it');
    replay(transport, [chat(4, 'user', 'm2', 'by date'), chat(5, 'user', 'm3', 'newest first'), chat(6, 'user', 'm4', 'And what is the weather?')]);
    assert.equal(adapter.getSnapshot().threads.length, 4);
    // The run took the next two: they are no threads of their own, and the fourth waits its turn.
    replay(transport, [joined(7, 2, 1200)]);
    assert.deepEqual(threads(), [['m4', 'running', 'Working on it'], ['m1', 'running', 'Working on it']]);
    assert.notEqual(adapter.getSnapshot().threads[1].time, before, 'taking them is the task\'s latest news');
    // A step is the oldest waiting task's, not the newest's.
    replay(transport, [step(8, 'room')]);
    assert.deepEqual(threads(), [['m4', 'running', 'Working on it'], ['m1', 'running', 'Using its computer']]);
    // So is the answer; the next answer is the next task's.
    replay(transport, [chat(9, 'agent', 'm5', 'Sorted by date, newest first.')]);
    assert.deepEqual(threads(), [['m4', 'running', 'Working on it'], ['m1', 'completed', 'Answered']]);
    replay(transport, [chat(10, 'agent', 'm6', 'Sunny and warm all day.')]);
    assert.deepEqual(threads(), [['m4', 'completed', 'Answered'], ['m1', 'completed', 'Answered']]);
    // More said to be taken than wait: those that wait are taken.
    replay(transport, [chat(11, 'user', 'm7', 'One'), chat(12, 'user', 'm8', 'Two'), joined(13, 9), chat(14, 'agent', 'm9', 'Both are done now.')]);
    assert.deepEqual(threads().map(([id, state]) => [id, state]), [['m7', 'completed'], ['m4', 'completed'], ['m1', 'completed']]);
});
/** The chat as the broker says it: one event after another, by itself numbered. */
const theChat = () => {
    const { transport, adapter } = connected();
    let seq = 0;
    const tell = body => replay(transport, [sampleEvent(++seq, seq, body)]);
    const message = (author, id, text, run) => tell({ kind: 'chat_message', chat_id: 'local', message_id: id, author, text, ...(run === undefined ? {} : { run }) });
    return {
        adapter,
        asks: (id, text = `Do ${id}`) => message('user', id, text),
        replies: (run, text = `From ${run}`) => message('agent', `r${seq}`, text, run),
        notice: text => message('system', `n${seq}`, text),
        /** The run's own record, which says what kind it was. */
        ended: (run, chat) => tell({ kind: 'activity', state: 'success', event: { event: 'run_summary', event_id: `${run}:summary`, run_id: run, cell_id: run, ts: sampleTime(seq), chat, tools: [], model_calls: 1, model_calls_refused: 0, peak_input_tokens: 10, output_tokens: 5 } }),
        works: text => tell({ kind: 'agent_status', state: 'working', detail: text }),
        idle: () => tell({ kind: 'agent_status', state: 'idle', detail: '' }),
        status: state => tell({ kind: 'agent_status', state, detail: '' }),
        step: tool => tell({ kind: 'agent_step', tool, tokens: 40 }),
        joined: count => tell({ kind: 'messages_joined', count }),
        /** Each task, oldest first: how it stands, and what's said of it. */
        tasks: () => Object.fromEntries(adapter.getSnapshot().threads.filter(({ id }) => !id.endsWith(':summary')).reverse().map(({ id, statusTitle, summary }) => [id, statusTitle === 'Answered' ? summary : statusTitle])),
    };
};
test('a task is ended by the reply of the run that answers it, and by no other (#1415)', () => {
    const chat = theChat();
    chat.idle();
    chat.asks('m1');
    assert.deepEqual(chat.tasks(), { m1: 'Not answered' });
    chat.works('Do m1');
    chat.step('room');
    // A schedule's answer, one whose run is known already, and a notice: none is the task's.
    chat.replies('run-s1', 'Time to water the plants.');
    chat.ended('run-s1', false);
    chat.ended('run-s2', false);
    chat.replies('run-s2', 'It will rain all day tomorrow.');
    chat.notice('Your backup didn’t run.');
    chat.replies(undefined, 'Nobody says who wrote this.');
    assert.deepEqual(chat.tasks(), { m1: 'Using its computer' });
    assert.equal(chat.adapter.usage.written('main'), 40);
    // The steps after it are the task's still.
    chat.step('web_search');
    assert.deepEqual(chat.tasks(), { m1: 'Searching the web' });
    // Its own: its run is known a moment later, whatever came between.
    chat.replies('run-1', 'The notes are sorted by date now.');
    assert.deepEqual(chat.tasks(), { m1: 'Searching the web' }, 'not known yet whose it is');
    chat.idle();
    assert.deepEqual(chat.tasks(), { m1: 'Over' });
    assert.deepEqual([chat.adapter.usage.written('main'), chat.adapter.usage.waitingSince('main')], [null, null]);
    const over = chat.adapter.getSnapshot().threads.find(({ id }) => id === 'm1');
    assert.deepEqual([over.state, over.summary, over.lanes[0].rows.length], ['interrupted', 'It’s over. The chat says what came of it.', 0], 'not said to be completed');
    assert.ok(over.endedAt !== null && validThreadCopy(over.name, over.subtitle, over.statusTitle));
    chat.asks('m2');
    chat.works('Do m2');
    chat.ended('run-1', true);
    assert.deepEqual(chat.tasks(), { m1: 'The notes are sorted by date now.', m2: 'Working on it' });
    // Known before the reply, as when both are said again.
    chat.ended('run-2', true);
    chat.replies('run-2', 'Everything you asked for is done.');
    assert.deepEqual(chat.tasks(), { m1: 'The notes are sorted by date now.', m2: 'Everything you asked for is done.' });
});
test('a run that failed or was stopped ends its task without an answer, and the next task is the next run’s (#1415)', () => {
    const chat = theChat();
    chat.asks('m1');
    chat.works('Do m1');
    chat.asks('m2', 'Then this:\nwith more to it');
    chat.asks('m3', 'x'.repeat(81));
    // The notice names no run: the broker's next word says the first is over.
    chat.notice('You stopped it.');
    assert.deepEqual(chat.tasks(), { m1: 'Working on it', m2: 'Working on it', m3: 'Working on it' });
    chat.works('Then this:…');
    chat.step(null);
    assert.deepEqual(chat.tasks(), { m1: 'Over', m2: 'Thinking', m3: 'Working on it' });
    // Whatever the broker says besides, it works on it.
    chat.status('stalled');
    // A schedule's answer comes as the second fails: not its answer.
    chat.replies('run-s', 'Time to water the plants.');
    chat.works(`${'x'.repeat(80)}…`);
    chat.ended('run-s', false);
    assert.deepEqual(chat.tasks(), { m1: 'Over', m2: 'Over', m3: 'Working on it' });
    chat.replies('run-3', 'All the letters are the same.');
    chat.ended('run-3', true);
    chat.idle();
    assert.equal(chat.tasks()['m3'], 'All the letters are the same.');
    // Said to be over before its answer came: the answer is still its own, and a nameless word isn't.
    chat.asks('m0');
    chat.works('Do m0');
    chat.idle();
    chat.replies(undefined, 'Nobody says who wrote this.');
    chat.replies('run-0', 'It came a moment too late.');
    assert.equal(chat.tasks()['m0'], 'Over');
    chat.ended('run-0', true);
    assert.equal(chat.tasks()['m0'], 'It came a moment too late.');
    assert.equal(chat.adapter.getSnapshot().threads.find(({ id }) => id === 'm0').state, 'completed');
    // Two answers to one task: the first stays.
    chat.asks('m4');
    chat.works('Do m4');
    chat.replies('run-4', 'The first answer to it here.');
    chat.replies('run-5', 'The other answer to it here.');
    chat.ended('run-4', true);
    chat.ended('run-5', true);
    assert.equal(chat.tasks()['m4'], 'The first answer to it here.');
});
test('messages a run took in, out of steps with Keep going, and one the broker names before it’s shown (#1415)', () => {
    const chat = theChat();
    chat.idle();
    chat.asks('m1');
    chat.works('Do m1');
    chat.asks('m2');
    chat.joined(1);
    chat.replies('run-1', 'I ran out of steps before the end.');
    chat.idle();
    chat.asks('m3', 'Keep going.');
    chat.works('Keep going.');
    chat.ended('run-1', true);
    assert.deepEqual(chat.tasks(), { m1: 'I ran out of steps before the end.', m3: 'Working on it' });
    // Stopped, and pressed again: the same words are the new one's.
    chat.idle();
    chat.asks('m4', 'Keep going.');
    chat.works('Keep going.');
    assert.deepEqual([chat.tasks()['m3'], chat.tasks()['m4']], ['Over', 'Working on it']);
    // The run before ends as the next message is on its way: it's named first, and shown after.
    chat.works('Do m5');
    chat.asks('m5');
    chat.asks('m6');
    assert.deepEqual([chat.tasks()['m4'], chat.tasks()['m5'], chat.tasks()['m6']], ['Over', 'Working on it', 'Working on it']);
});
test('after a restart, each answer shown again is the one to the message before it (#1415)', () => {
    const chat = theChat();
    chat.asks('lost');
    chat.works('Do lost');
    // Hatchling is back: nothing goes on. It shows what it kept, then what it never answered.
    chat.idle();
    assert.deepEqual(chat.tasks(), { lost: 'Over' });
    chat.notice('Earlier in this conversation.');
    chat.asks('e1', 'Keep going.');
    chat.asks('e2');
    chat.notice('This is what was kept.');
    chat.asks('k1');
    chat.replies('run-1', 'This is the first answer kept.');
    chat.asks('k2');
    chat.replies('run-2', 'This is the second answer kept.');
    chat.asks('k3');
    chat.replies(undefined, 'This one is from before runs were named.');
    chat.notice('Not answered, as Hatchling stopped.');
    chat.asks('u1');
    chat.ended('run-1', true);
    chat.ended('run-2', true);
    const kept = { lost: 'Over', e1: 'Over', e2: 'Over', k1: 'This is the first answer kept.', k2: 'This is the second answer kept.', k3: 'This one is from before runs were named.' };
    assert.deepEqual(chat.tasks(), { ...kept, u1: 'Not answered' });
    // The next message is worked on: the one left by the stop never will be, though it says the same.
    chat.asks('u2', 'Do u1');
    chat.works('Do u1');
    assert.deepEqual(chat.tasks(), { ...kept, u1: 'Over', u2: 'Working on it' });
});
test('local API calls are a thread of their own: one lane per caller, one row per call, never its content', () => {
    const { transport, adapter } = connected();
    const call = (seq, caller, request, outcome, capabilities) => sampleEvent(seq, seq, { kind: 'activity', state: outcome === 'served' ? 'success' : 'failed', event: { event: 'api_call', event_id: `api-${seq}`, run_id: 'api', ts: sampleTime(seq), caller, capabilities, request, outcome } });
    replay(transport, [
        sampleEvent(1, 1, sampleActivity(1, 'pending', { event: 'subagent_progress', child_id: 'late', note: 'Halfway.', steps_spent: 2 })),
        call(2, 'uid 1000', 'hello', 'served', ['goals:read']),
        call(3, 'uid 1000', 'manage_schedule', 'served', ['goals:read']),
        call(4, 'token caller', 'send_message', 'refused', []),
        call(5, 'uid 1000', 'invoke_skill', 'refused', ['goals:read']),
    ]);
    const threads = adapter.getSnapshot().threads;
    assert.deepEqual(threads.map(item => item.id), ['api', SAMPLE_RUN], 'newest first, by first appearance');
    const api = threads[0];
    assert.deepEqual([api.name, api.subtitle, api.statusTitle, api.state, api.verdict], ['Local API calls', '4 calls · 2 served, 2 refused', 'API calls recorded', 'completed', null]);
    assert.ok(validThreadCopy(api.name, api.subtitle, api.statusTitle));
    assert.equal(api.summary, '4 calls from 2 callers: 2 served, 2 refused.');
    assert.equal(api.time, '09:00');
    assert.deepEqual(api.pendingSteps, []);
    assert.deepEqual(api.lanes.map(item => [item.id, item.name, item.parentId, item.rows.length]), [['api:0', 'uid 1000', null, 3], ['api:1', 'token caller', null, 1]]);
    assert.deepEqual(api.lanes.flatMap(item => item.rows).map(row => [row.title, row.subtitle, row.status, row.outputFailed, row.icon, row.phase]), [
        ['Connected', 'Served, with 1 capability', 'success', false, 'check', 'action'],
        ['Changed a schedule', 'Served, with 1 capability', 'success', false, 'check', 'action'],
        ['Ran a skill', 'Refused, with 1 capability', 'failed', true, 'warning', 'action'],
        ['Sent a message', 'Refused, with 0 capabilities', 'failed', true, 'warning', 'action'],
    ]);
    const [hello, , skill] = api.lanes[0].rows;
    assert.equal(hello.report, 'uid 1000: connected. The API served it, with the caller\'s 1 capability.');
    assert.equal(skill.report, 'uid 1000: ran a skill. The API refused it before any part of Hatchling acted on it. The caller held 1 capability.');
    assert.deepEqual([hello.id, hello.laneId, hello.startedAt, hello.endedAt, hello.durationMs], ['api-2', 'api:0', sampleTime(2), sampleTime(2), null]);
    // Every kind of request has its own words.
    const kinds = ['hello', 'subscribe', 'send_message', 'new_conversation', 'stop_run', 'decide', 'manage_schedule', 'invoke_skill', 'open_artifact', 'share_artifact', 'attach_artifact', 'save_file', 'take_control', 'return_control', 'stop_browser'];
    const every = connected();
    replay(every.transport, kinds.map((request, index) => call(index + 1, 'uid 1000', request, 'served', [])));
    const titles = every.adapter.getSnapshot().threads[0].lanes[0].rows.map(row => row.title);
    assert.equal(new Set(titles).size, kinds.length);
    assert.equal(every.adapter.getSnapshot().threads[0].subtitle, '15 calls · 15 served, 0 refused');
});
test('coding-harness runs are a thread of their own: one lane per harness, one row per run, never a hash', () => {
    const { transport, adapter } = connected();
    const states = { done: 'success', needs_clarification: 'partial', failed: 'failed', timed_out: 'failed', refused: 'failed' };
    const run = (seq, harness, outcome, files) => sampleEvent(seq, seq, { kind: 'activity', state: states[outcome], event: { event: 'harness_run', event_id: `harness-${seq}`, run_id: 'harness', ts: sampleTime(seq), harness, binary_sha256: 'c'.repeat(64), brief_sha256: 'd'.repeat(64), outcome, files_changed: files } });
    replay(transport, [
        sampleEvent(1, 1, sampleActivity(1, 'pending', { event: 'subagent_progress', child_id: 'late', note: 'Halfway.', steps_spent: 2 })),
        run(2, 'claude-code', 'done', 2),
        run(3, 'codex-cli', 'needs_clarification', 0),
        run(4, 'claude-code', 'failed', 1),
        run(5, 'claude-code', 'timed_out', 0),
        run(6, 'codex-cli', 'refused', 0),
        run(7, 'aider', 'done', 1),
    ]);
    const threads = adapter.getSnapshot().threads;
    assert.deepEqual(threads.map(item => item.id), ['harness', SAMPLE_RUN]);
    const harness = threads[0];
    assert.deepEqual([harness.name, harness.subtitle, harness.statusTitle, harness.state, harness.verdict], ['Coding harness runs', '6 runs · 2 finished, 4 did not', 'Harness runs recorded', 'completed', null]);
    assert.ok(validThreadCopy(harness.name, harness.subtitle, harness.statusTitle));
    assert.equal(harness.summary, '6 runs of 3 harnesses: 2 finished, 4 did not.');
    assert.equal(harness.time, '09:00');
    assert.deepEqual(harness.pendingSteps, []);
    assert.deepEqual(harness.lanes.map(item => [item.id, item.name, item.parentId, item.rows.length]), [['harness:0', 'Claude Code', null, 3], ['harness:1', 'Codex CLI', null, 2], ['harness:2', 'aider', null, 1]]);
    assert.deepEqual(harness.lanes.flatMap(item => item.rows).map(row => [row.title, row.subtitle, row.status, row.outputFailed, row.icon, row.phase]), [
        ['Finished its task', 'Changed 2 files', 'success', false, 'check', 'action'],
        ['Did not finish', 'Changed 1 file', 'failed', true, 'warning', 'action'],
        ['Ran out of time', 'Changed 0 files', 'failed', true, 'clock', 'action'],
        ['Asked a question', 'Changed 0 files', 'partial', false, 'warning', 'action'],
        ['Refused before it started', 'Changed 0 files', 'failed', true, 'warning', 'action'],
        ['Finished its task', 'Changed 1 file', 'success', false, 'check', 'action'],
    ]);
    const [first] = harness.lanes[0].rows;
    assert.equal(first.report, 'Claude Code finished its task, changing 2 files. Hatchling pinned the exact program that ran, and keeps a hash of the brief it was given. Any changes are a patch for review, not applied.');
    assert.deepEqual([first.id, first.laneId, first.startedAt, first.endedAt, first.durationMs], ['harness-2', 'harness:0', sampleTime(2), sampleTime(2), null]);
    assert.match(harness.lanes[1].rows[0].report, /^Codex CLI stopped to ask a question, which the next brief answers,/);
    for (const row of harness.lanes.flatMap(item => item.rows))
        for (const words of [row.title, row.subtitle, row.report])
            assert.doesNotMatch(words, /cccc|dddd|harness-\d/, `${row.id} shows no hash or id`);
});
test('files sent into the agent\'s inbox are a thread of their own: a row per file by the inbox\'s name, never the owner\'s', () => {
    const { transport, adapter } = connected();
    const states = { placed: 'success', refused: 'failed', unknown: 'interrupted', abandoned: 'interrupted' };
    const file = (seq, id, ended, name, bytes) => sampleEvent(seq, seq, { kind: 'activity', state: states[ended], event: { event: 'file_in', event_id: `api-${id}`, run_id: 'api', ts: sampleTime(seq), ...(name === null ? {} : { name }), bytes, ended } });
    replay(transport, [
        file(1, 1, 'placed', '0001-notes.txt', 512),
        file(2, 2, 'refused', null, 2048),
        file(3, 3, 'unknown', null, 3 * 1048576),
        // The same line seen again changes nothing.
        file(4, 3, 'unknown', null, 3 * 1048576),
        // The chat's own word of a file in has no view of its own yet.
        sampleEvent(5, 5, { kind: 'file_in', chat_id: 'local', message_id: 'file-1', name: '../owner name.txt', placed_as: '0001-notes.txt', bytes: 512, holds_secret: true }),
        file(6, 6, 'placed', '0002-one', 1),
        file(7, 7, 'abandoned', null, 4096),
    ]);
    const threads = adapter.getSnapshot().threads;
    assert.deepEqual(threads.map(item => item.id), ['api:files']);
    const files = threads[0];
    assert.deepEqual([files.name, files.subtitle, files.statusTitle, files.state, files.verdict], ['Files for the agent', '5 files · 2 put in its inbox', 'Files recorded', 'completed', null]);
    assert.ok(validThreadCopy(files.name, files.subtitle, files.statusTitle));
    assert.equal(files.summary, '5 files sent to the agent: 2 put in its inbox, 3 not.');
    assert.deepEqual(files.pendingSteps, []);
    assert.deepEqual(files.lanes.map(item => [item.id, item.name, item.parentId, item.rows.length]), [['api:files', 'Into the agent’s inbox', null, 5]]);
    assert.deepEqual(files.lanes[0].rows.map(row => [row.title, row.subtitle, row.status, row.outputFailed, row.icon, row.phase]), [
        ['Put a file in the agent’s inbox', '0001-notes.txt, 512 bytes', 'success', false, 'file', 'action'],
        ['A file wasn’t put in the agent’s inbox', 'A file of 2 KB', 'failed', true, 'warning', 'action'],
        ['Not known whether a file was put', 'A file of 3 MB', 'interrupted', false, 'warning', 'action'],
        ['Put a file in the agent’s inbox', '0002-one, 1 byte', 'success', false, 'file', 'action'],
        ['A file was let go before it was whole', 'A file of 4 KB', 'interrupted', false, 'warning', 'action'],
    ]);
    const [first, refused] = files.lanes[0].rows;
    assert.equal(first.report, '0001-notes.txt, 512 bytes. The agent can read it there, and can change none of it. The agent reads it at /workspace/inbox/0001-notes.txt.');
    assert.equal(refused.report, 'A file of 2 KB. It wasn’t taken, and nothing was put. Hatchling said why when it was sent.');
    assert.deepEqual([first.id, first.laneId, first.startedAt, first.endedAt, first.durationMs], ['api-1', 'api:files', sampleTime(1), sampleTime(1), null]);
    for (const row of files.lanes[0].rows)
        for (const words of [row.title, row.subtitle, row.report])
            assert.doesNotMatch(words, /owner name|\.\.\//, `${row.id} shows the owner's name`);
});
test('files the agent gave are a thread of their own: a row per file by the broker\'s name, and how each ended', () => {
    const { transport, adapter } = connected();
    const states = { offered: 'success', withheld: 'failed', unchecked: 'interrupted', refused: 'failed' };
    const file = (seq, id, ended, name, bytes, files = null) => sampleEvent(seq, seq, { kind: 'activity', state: states[ended], event: { event: 'file_out', event_id: `session-1:file-out-${id}`, run_id: 'session-1', ts: sampleTime(seq), ...(name === null ? {} : { name }), bytes, ended, ...(files === null ? {} : { files }) } });
    replay(transport, [
        file(1, 1, 'offered', 'report.pdf', 2048),
        file(2, 2, 'withheld', null, 12),
        file(3, 3, 'unchecked', null, 5),
        // A name the broker never gives is shown as none.
        file(4, 4, 'refused', '../not‮a name', 0),
        // The same line seen again changes nothing.
        file(5, 1, 'offered', 'report.pdf', 2048),
    ]);
    const threads = adapter.getSnapshot().threads;
    assert.deepEqual(threads.map(item => item.id), ['session-1:given']);
    const given = threads[0];
    assert.deepEqual([given.name, given.subtitle, given.statusTitle, given.state, given.verdict], ['Files from the agent', '4 files · 1 given to you', 'Files recorded', 'completed', null]);
    assert.ok(validThreadCopy(given.name, given.subtitle, given.statusTitle));
    assert.equal(given.summary, '4 files from the agent: 1 given to you, 3 not.');
    assert.deepEqual(given.lanes.map(item => [item.id, item.name, item.rows.length]), [['session-1:given', 'To you, from the agent’s computer', 4]]);
    assert.deepEqual(given.lanes[0].rows.map(row => [row.title, row.subtitle, row.status, row.outputFailed, row.icon]), [
        ['Gave you a file', 'report.pdf, 2 KB', 'success', false, 'file'],
        ['A file was withheld', 'A file of 12 bytes', 'failed', true, 'warning'],
        ['A file couldn’t be checked', 'A file of 5 bytes', 'interrupted', false, 'warning'],
        ['A file wasn’t given', 'A file of 0 bytes', 'failed', true, 'warning'],
    ]);
    assert.equal(given.lanes[0].rows[0].report, 'report.pdf, 2 KB. Hatchling keeps it for you in its Library.');
    assert.match(given.lanes[0].rows[1].report, /held a secret Hatchling keeps/u);
});
test('a run Hatchling stopped while it answered is a thread of its own, with how many commands were lost and never what they were', () => {
    const { transport, adapter } = connected();
    const stopped = (seq, run, lost) => sampleEvent(seq, seq, { kind: 'activity', state: 'interrupted', event: { event: 'run_interrupted', event_id: `${run}:interrupted`, run_id: run, ts: sampleTime(seq), lost } });
    replay(transport, [
        stopped(1, 'run-a', 2),
        stopped(2, 'run-b', 1),
        stopped(3, 'run-c', 0),
        // The same line seen again changes nothing.
        stopped(4, 'run-a', 2),
    ]);
    const threads = adapter.getSnapshot().threads;
    assert.deepEqual(threads.map(item => item.id), ['run-c:interrupted:stopped', 'run-b:interrupted:stopped', 'run-a:interrupted:stopped']);
    for (const thread of threads)
        assert.ok(validThreadCopy(thread.name, thread.subtitle, thread.statusTitle), thread.subtitle);
    const [none, one, two] = threads;
    assert.deepEqual([two.name, two.subtitle, two.statusTitle, two.state, two.verdict], ['An answer Hatchling stopped', '2 commands lost when it stopped', 'Interrupted', 'interrupted', 'interrupted']);
    assert.equal(two.summary, 'Hatchling stopped before it answered you. It lost 2 commands in its computer. Nothing was run again.');
    assert.equal(one.summary, 'Hatchling stopped before it answered you. It lost 1 command in its computer. Nothing was run again.');
    assert.equal(none.subtitle, 'No command was running then');
    assert.equal(none.summary, 'Hatchling stopped before it answered you. No command was running in its computer. Nothing was run again.');
    assert.deepEqual(two.lanes.map(item => [item.id, item.name, item.rows.length]), [['run-a:interrupted:stopped', 'When Hatchling came back', 1]]);
    const [row] = two.lanes[0].rows;
    assert.deepEqual([row.id, row.title, row.status, row.outputFailed, row.icon, row.startedAt, row.report], ['run-a:interrupted', 'Stopped before it answered', 'interrupted', false, 'warning', sampleTime(1), two.summary]);
});
test('a call that ended is a thread of its own, with how long it was and never what was said', () => {
    const { transport, adapter } = connected();
    const called = (seq, id, seconds) => sampleEvent(seq, seq, { kind: 'activity', state: 'success', event: { event: 'called', event_id: id, run_id: 'api', ts: sampleTime(seq), seconds } });
    replay(transport, [
        called(1, 'c-1', 1), called(2, 'c-2', 59), called(3, 'c-3', 60), called(4, 'c-4', 750),
        // The same line seen again changes nothing.
        called(5, 'c-1', 1),
    ]);
    const threads = adapter.getSnapshot().threads;
    assert.deepEqual(threads.map(item => [item.id, item.subtitle]), [['c-4:called', 'It lasted 13 minutes'], ['c-3:called', 'It lasted 1 minute'], ['c-2:called', 'It lasted 59 seconds'], ['c-1:called', 'It lasted 1 second']]);
    for (const thread of threads)
        assert.ok(validThreadCopy(thread.name, thread.subtitle, thread.statusTitle), thread.subtitle);
    const [last] = threads;
    assert.deepEqual([last.name, last.statusTitle, last.state, last.verdict], ['A call with the agent', 'Call ended', 'completed', null]);
    assert.equal(last.summary, 'You had a call with the agent. It lasted 13 minutes. What was said in it is in your chat; its sound was never kept.');
    const [row] = last.lanes[0].rows;
    assert.deepEqual([last.lanes.length, last.lanes[0].rows.length, row.id, row.title, row.status, row.report, row.startedAt], [1, 1, 'c-4', 'The call ended', 'success', last.summary, sampleTime(4)]);
});
test('what goes on now is read as a run starts and as it\'s over, however that was, and the owner\'s Stop names it (#1584)', async () => {
    const { transport, adapter } = connected();
    const reads = () => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'list_schedule_runs');
    const say = async (running) => {
        answer(transport, reads().at(-1).request_id, { result: 'schedule_runs', running, stopped: [] });
        await flush();
    };
    const run = { schedule_id: 'sch-1', run: 'run-1', since: 1790000000 };
    assert.equal(reads().length, 1, 'asked for on connecting');
    await say([run]);
    assert.equal(adapter.attention.running('sch-1').run, 'run-1');
    for (const [at, outcome] of ['fired', 'completed', 'failed', 'ended'].entries()) {
        transport.deliver(sampleEvent(at + 1, at + 1, { kind: 'schedule', outcome, schedule_id: 'sch-1', ...(outcome === 'failed' ? { detail: 'the run failed' } : {}) }));
        await flush();
        assert.equal(reads().length, at + 2, outcome);
        await say([run]);
    }
    const stopping = adapter.attention.stopRun('sch-1', 'run-1');
    const stop = transport.last();
    assert.deepEqual(stop.action, { action: 'stop_schedule_run', schedule_id: 'sch-1', run: 'run-1' });
    answer(transport, stop.request_id, { result: 'schedule_run_stopped', schedule_id: 'sch-1', run: 'run-1' });
    await flush();
    await say([]);
    assert.deepEqual(await stopping, { ok: true, message: 'Stopped.' });
    assert.equal(adapter.attention.running('sch-1'), undefined);
});
test('where a run got to is read once the lists are, as they are on connecting and when a run is over, and the owner\'s Clear names the schedule', async () => {
    const { transport, adapter } = connected();
    const asked = action => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === action);
    const lists = async () => {
        for (const [op, outcome] of [['list', { result: 'listed', schedules: [] }], ['list-parked', { result: 'parked', parked: [] }], ['list-held-hooks', { result: 'held-hooks', hooks: [] }]]) {
            answer(transport, asked('manage_schedule').filter(frame => frame.action.op.op === op).at(-1).request_id, { result: 'schedule', outcome });
            await flush();
        }
    };
    const notes = async (...kept) => {
        answer(transport, asked('list_schedule_notes').at(-1).request_id, { result: 'schedule_notes', notes: kept, next: null, unread: false });
        await flush();
    };
    const note = { schedule_id: 'sch-1', text: 'Done: page 1. Left: page 2.', at: 1790000000, cut: false };
    assert.equal(asked('list_schedule_notes').length, 0);
    await lists();
    await notes();
    assert.equal(adapter.attention.note('sch-1'), undefined);
    transport.deliver(sampleEvent(1, 1, { kind: 'schedule', outcome: 'completed', schedule_id: 'sch-1' }));
    await flush();
    await lists();
    assert.equal(asked('list_schedule_notes').length, 2);
    await notes(note);
    assert.equal(adapter.attention.note('sch-1').text, note.text);
    const clearing = adapter.attention.clearNote('sch-1');
    const clear = transport.last();
    assert.deepEqual(clear.action, { action: 'clear_schedule_note', schedule_id: 'sch-1' });
    answer(transport, clear.request_id, { result: 'schedule_note_cleared', schedule_id: 'sch-1' });
    await flush();
    await notes();
    assert.deepEqual(await clearing, { ok: true, message: 'Cleared.' });
    assert.equal(adapter.attention.note('sch-1'), undefined);
});
test('where runs got to is let go of, and read anew, after each thing that has Hatchling let go of it', async () => {
    const { transport, adapter } = connected();
    const notes = () => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'list_schedule_notes');
    const note = { schedule_id: 'sch-1', text: 'Done: page 1. Left: page 2.', at: 1790000000, cut: false };
    const keep = async () => {
        answer(transport, notes().at(-1).request_id, { result: 'schedule_notes', notes: [note], next: null, unread: false });
        await flush();
        assert.equal(adapter.attention.note('sch-1').text, note.text);
    };
    const does = async (action, result, goes) => {
        const before = notes().length;
        const from = transport.sent.length;
        void action();
        await flush();
        const [asked] = transport.sent.slice(from);
        answer(transport, asked.request_id, result);
        await flush();
        const what = JSON.stringify(asked.action);
        assert.equal(adapter.attention.note('sch-1') === undefined, goes, what);
        assert.equal(notes().length - before, goes ? 1 : 0, what);
        if (goes)
            await keep();
    };
    void adapter.attention.readNotes();
    await flush();
    await keep();
    const said = outcome => ({ result: 'said', outcome });
    const memory = outcome => ({ result: 'memory', outcome });
    const counts = { kept: 0, changed: 0, forgotten: 1 };
    const isRefused = { result: 'refused', reason: 'unavailable' };
    await does(() => adapter.whatYouSaid.forgetAll(), isRefused, false);
    await does(() => adapter.whatYouSaid.forgetAll(), said({ result: 'forgotten' }), true);
    await does(() => adapter.whatYouSaid.keep(false), said({ result: 'kept', on: false }), true);
    await does(() => adapter.whatYouSaid.keep(true), said({ result: 'kept', on: true }), false);
    await does(() => adapter.conversations.start('main'), { result: 'conversation_started', chat_id: 'local' }, false);
    await does(() => adapter.conversations.start('main', undefined, true), { result: 'conversation_started', chat_id: 'local' }, true);
    await does(() => adapter.memoryDetails.saveDocument('a', '1', false), memory({ result: 'would_save', ...counts }), false);
    await does(() => adapter.memoryDetails.saveDocument('a', '1', true), memory({ result: 'saved', ...counts, text: 'a', version: '2' }), true);
    await does(() => adapter.memoryDetails.forget('user/a'), memory({ result: 'forgotten' }), true);
    await does(() => adapter.review.decide('item-1', true), { result: 'review', outcome: { result: 'not_found' } }, true);
    await does(() => adapter.review.decide('item-1', false), { result: 'review', outcome: { result: 'not_found' } }, false);
});
test('a schedule\'s run that the owner stopped is a thread of its own, once (#1584)', () => {
    const { transport, adapter } = connected();
    const stopped = seq => sampleEvent(seq, seq, { kind: 'activity', state: 'interrupted', event: { event: 'run_stopped', event_id: 'run-1:stopped', run_id: 'run-1', ts: sampleTime(seq), schedule_id: 'sch-1' } });
    replay(transport, [stopped(1), stopped(2)]);
    const threads = adapter.getSnapshot().threads;
    assert.deepEqual(threads.map(item => [item.id, item.state, item.statusTitle, item.name]), [['run-1:stopped:halted', 'interrupted', 'You stopped it', 'A schedule’s run you stopped']]);
    assert.ok(validThreadCopy(threads[0].name, threads[0].subtitle, threads[0].statusTitle));
    const [row] = threads[0].lanes[0].rows;
    assert.deepEqual([row.title, row.status, row.outputFailed], ['You stopped it', 'interrupted', false]);
    assert.match(row.report, /Nothing it said after that was delivered, and it isn’t tried again/u);
});
test('a stopped run is named as its schedule is, when that\'s known, and one whose schedule was removed says that (#1584)', async () => {
    const { transport, adapter } = connected();
    const asked = (op, outcome) => answer(transport, transport.sent.find(frame => frame.type === 'action' && frame.action.action === 'manage_schedule' && frame.action.op.op === op).request_id, { result: 'schedule', outcome });
    const schedule = (id, task) => ({ id, kind: 'task', channel: 'local', when: { every: 'cron', expr: '0 8 * * *', tz: 'UTC' }, ...(task === undefined ? {} : { task }), grants: [], next_due: 1790000000 });
    asked('list', { result: 'listed', schedules: [schedule('sch-1', 'Look at the news of the day for me'), schedule('sch-2')] });
    await flush();
    asked('list-parked', { result: 'parked', parked: [] });
    await flush();
    asked('list-held-hooks', { result: 'held-hooks', hooks: [] });
    await flush();
    const stopped = (seq, schedule_id, more = {}) => sampleEvent(seq, seq, { kind: 'activity', state: 'interrupted', event: { event: 'run_stopped', event_id: `run-${seq}:stopped`, run_id: `run-${seq}`, ts: sampleTime(seq), schedule_id, ...more } });
    replay(transport, [stopped(1, 'sch-1'), stopped(2, 'sch-2'), stopped(3, 'sch-gone', { removed: true })]);
    await flush();
    const threads = adapter.getSnapshot().threads;
    assert.deepEqual(threads.map(item => [item.name, item.statusTitle]), [
        ['A run of a schedule that was removed', 'It was stopped'],
        ['A schedule’s run you stopped', 'You stopped it'],
        ['You stopped “Look at the news of the…”', 'You stopped it'],
    ]);
    for (const thread of threads)
        assert.ok(validThreadCopy(thread.name, thread.subtitle, thread.statusTitle), thread.name);
    assert.match(threads[0].summary, /^Its schedule was removed while this run went on/u);
    assert.doesNotMatch(threads[0].summary, /You stopped/u);
});
test('a script\'s run on a schedule is a thread of its own, with how it went and never what it printed (WO-079)', () => {
    const { transport, adapter } = connected();
    const script = (seq, id, end, printed = 0) => sampleEvent(seq, seq, { kind: 'activity', state: 'success', event: { event: 'script_ran', event_id: id, run_id: 'sch-1', ts: sampleTime(seq), schedule_id: 'sch-1', sha256: 'ab', ran: { at: 1790000000, end, ran_ms: 1200, printed } } });
    replay(transport, [
        script(1, 's-1', { how: 'done' }, 40), script(2, 's-2', { how: 'exited', code: 1 }), script(3, 's-3', { how: 'busy' }),
        // The same line seen again changes nothing.
        script(4, 's-1', { how: 'lost' }),
        script(5, 's-5', { how: 'lost' }), script(6, 's-6', { how: 'not-started' }),
    ]);
    const threads = adapter.getSnapshot().threads;
    assert.deepEqual(threads.map(item => [item.id, item.state, item.statusTitle, item.subtitle]), [
        ['s-6:script', 'failed', 'Script didn’t run', 'Didn’t start, so it did nothing'],
        ['s-5:script', 'failed', 'Script failed', 'Cut short: the agent’s computer stopped'],
        ['s-3:script', 'interrupted', 'Script didn’t run', 'Didn’t run: the agent’s computer was busy for an hour'],
        ['s-2:script', 'failed', 'Script failed', 'Failed with exit code 1 and printed nothing'],
        ['s-1:script', 'completed', 'Script ran', 'Ran and printed 40 bytes'],
    ]);
    for (const thread of threads)
        assert.ok(validThreadCopy(thread.name, thread.subtitle, thread.statusTitle), thread.subtitle);
    const [row] = threads[4].lanes[0].rows;
    assert.deepEqual([row.id, row.status, row.outputFailed, row.durationMs, row.report], ['s-1', 'success', false, 1200, threads[4].summary]);
    assert.match(row.report, /with no AI\. Ran and printed 40 bytes\. What it printed is in your chat\. The copy that ran has the SHA-256 ab\./u);
    const [failed] = threads[3].lanes[0].rows;
    assert.deepEqual([failed.status, failed.outputFailed, failed.icon], ['failed', true, 'warning']);
    assert.match(failed.report, /and printed nothing\. The copy that ran/u);
    // What never started isn't told as a run. Busy is no failure, and no success either, as the event contract says.
    for (const [index, status, failure] of [[0, 'failed', true], [2, 'interrupted', false]]) {
        const [idle] = threads[index].lanes[0].rows;
        assert.deepEqual([idle.title, idle.status, idle.outputFailed], ['The script didn’t run', status, failure]);
        assert.match(idle.report, /^A script you approved for a schedule was due\. Didn’t/u);
        assert.doesNotMatch(idle.report, /ran a script|copy that ran/u);
    }
});
test('a message said in a call says so, and a typed one says nothing', () => {
    const { transport, adapter } = connected();
    const sent = (seq, fields) => sampleEvent(seq, seq, { kind: 'chat_message', chat_id: 'local', message_id: `m-${seq}`, author: 'user', text: 'hello', ...fields });
    replay(transport, [sent(1, {}), sent(2, { spoken: true }), sent(3, { spoken: false })]);
    assert.deepEqual(adapter.getSnapshot().messages.filter(item => item.role === 'user').map(item => [item.id, item.source]), [['m-1', null], ['m-2', SAID], ['m-3', null]]);
});
test('a file the agent gave, or that was withheld, is the app\'s own notice by the broker\'s name, shown only when it is one', () => {
    const { transport, adapter } = connected();
    const file = (fields) => ({ id: 'f1', name: 'report.pdf', bytes: 2048, sha256: 'ab', kept_at: '2026-11-17T00:00:00Z', conversation: 1, ...fields });
    replay(transport, [
        sampleEvent(1, 1, { kind: 'file_offered', chat_id: 'local', message_id: 'file-a', file: file({}) }),
        sampleEvent(2, 2, { kind: 'file_offered', chat_id: 'local', message_id: 'file-b', file: file({ name: '../‮exe.txt <b>' }) }),
        sampleEvent(3, 3, { kind: 'file_withheld', chat_id: 'local', message_id: 'file-c', name: 'notes.txt' }),
        sampleEvent(4, 4, { kind: 'file_withheld', chat_id: 'local', message_id: 'file-d' }),
        sampleEvent(5, 5, { kind: 'file_withheld', chat_id: 'local', message_id: 'file-e', name: '.hidden' }),
        // Seen again in a replay, nothing doubles.
        sampleEvent(6, 1, { kind: 'file_offered', chat_id: 'local', message_id: 'file-a', file: file({}) }),
    ]);
    const messages = adapter.getSnapshot().messages.filter(message => message.id.startsWith('file-'));
    assert.deepEqual(messages.map(message => [message.id, message.kind, message.role, message.chatId]), [
        ['file-a', 'notice', 'agent', 'main'],
        ['file-b', 'notice', 'agent', 'main'],
        ['file-c', 'error', 'agent', 'main'],
        ['file-d', 'error', 'agent', 'main'],
        ['file-e', 'error', 'agent', 'main'],
    ]);
    assert.deepEqual(messages.map(message => message.text), [
        'Hatchling gave you a file: report.pdf, 2 KB. It is kept in Hatchling’s Library.',
        'Hatchling gave you a file, 2 KB. It is kept in Hatchling’s Library.',
        `Hatchling tried to give you a file, notes.txt, and it was withheld: ${WITHHELD}`,
        `Hatchling tried to give you a file and it was withheld: ${WITHHELD}`,
        `Hatchling tried to give you a file and it was withheld: ${WITHHELD}`,
    ]);
    for (const message of messages)
        assert.doesNotMatch(message.text, /‮|<|\.\.\/|hidden/u, 'a name that isn\'t one reached the chat');
});
test('a Library changed elsewhere is taken without a word in the chat or Activity', () => {
    const { transport, adapter } = connected();
    const before = adapter.getSnapshot();
    replay(transport, [sampleEvent(1, 1, { kind: 'library_changed' })]);
    const after = adapter.getSnapshot();
    assert.deepEqual(after.messages, before.messages);
    assert.deepEqual(after.threads, before.threads);
});
test('a Library name is plain ASCII, bounded, and never hidden', () => {
    for (const good of ['a', 'report.pdf', 'out_1-2.tar.gz', 'n'.repeat(64)])
        assert.ok(isLibraryName(good), good);
    for (const bad of ['', '.hidden', 'a/b', 'a b', 'café', 'a‮b', 'n'.repeat(65), '0001 x'])
        assert.ok(!isLibraryName(bad), bad);
});
test('a run\'s trail is a thread of its own: a row per tool by how its uses ended, and the model\'s calls', () => {
    const { transport, adapter } = connected();
    const tally = (tool, done, asked, refused, failed) => ({ tool, done, asked, refused, failed });
    const summary = (seq, chat, tools, calls, refused = 0, refusals) => sampleEvent(seq, seq, { kind: 'activity', state: 'success', event: { event: 'run_summary', event_id: `session-${seq}:summary`, run_id: `session-${seq}`, ts: sampleTime(seq), cell_id: `run-${seq}`, chat, tools, model_calls: calls, model_calls_refused: refused, peak_input_tokens: 5432, output_tokens: 310, ...(refusals ? { refusals } : {}) } });
    const tools = [tally('goals_read', 1, 0, 0, 0), tally('memory_propose', 0, 1, 1, 0), tally('web_page', 0, 0, 1, 1)];
    replay(transport, [summary(1, true, tools, 3), summary(2, false, [], 1, 2), summary(1, true, tools, 3)]);
    const threads = adapter.getSnapshot().threads;
    assert.deepEqual(threads.map(item => item.id), ['session-2:summary', 'session-1:summary'], 'a summary seen again changes nothing');
    const [background, chat] = threads;
    assert.deepEqual([chat.name, chat.subtitle, chat.statusTitle, chat.state, chat.chatId], ['What the chat run did', '3 tools · 3 model calls', 'Trail recorded', 'completed', 'main']);
    assert.ok(validThreadCopy(chat.name, chat.subtitle, chat.statusTitle));
    assert.equal(chat.summary, 'Used 3 tools, as Hatchling served them: read your goals, asked to remember something, read a web page.');
    assert.deepEqual(chat.lanes[0].rows.map(row => [row.title, row.subtitle, row.status, row.outputFailed, row.icon]), [
        ['Read your goals', '1 done', 'success', false, 'check'],
        ['Asked to remember something', '1 asked you · 1 refused', 'partial', false, 'warning'],
        ['Read a web page', '1 refused · 1 failed', 'failed', true, 'warning'],
        ['Called the model', '3 model calls · largest prompt 5.4K tokens', 'success', false, 'check'],
    ]);
    assert.deepEqual(timelineGroups(chat).flatMap(group => group.rows.map(row => row.title)), ['Read your goals', 'Asked to remember something', 'Read a web page', 'Called the model'], 'each row is its own step on the timeline');
    assert.equal(chat.lanes[0].rows[0].report, 'Read your goals: 1 done. Hatchling counted each use as it answered it, never from what the agent said.');
    assert.equal(chat.lanes[0].rows[3].report, 'The run made 3 model calls, as the model server reported them. Its largest prompt was 5432 tokens, which is how full the model\'s context got; it wrote 310 tokens in all.');
    assert.deepEqual([background.name, background.subtitle, 'chatId' in background], ['What background work did', '0 tools · 1 model call', false]);
    assert.ok(validThreadCopy(background.name, background.subtitle, background.statusTitle));
    assert.equal(background.summary, 'Used no tools: everything in its answer came from the model alone.');
    const model = background.lanes[0].rows[0];
    assert.deepEqual([model.subtitle, model.status, model.icon], ['1 model call · largest prompt 5.4K tokens · 2 held back by a limit or budget', 'partial', 'warning']);
    assert.match(model.report, /Hatchling held back 2 calls: a usage limit was reached, your limits or what's counted toward them couldn't be read, or the run's token budget was spent\.$/);
    const none = connected();
    replay(none.transport, [summary(3, false, [], 0, 1)]);
    const refusedOnly = none.adapter.getSnapshot().threads[0].lanes[0].rows[0];
    assert.equal(refusedOnly.subtitle, 'No model call answered · 1 held back by a limit or budget');
    assert.equal(refusedOnly.report, "The run made 0 model calls, as the model server reported them. Hatchling held back 1 call: a usage limit was reached, your limits or what's counted toward them couldn't be read, or the run's token budget was spent.");
    // v20 (#834): why a use was refused or failed, as Hatchling said it, under
    // its own tool's row only; a summary from before says none.
    const kept = "it's already kept: the agent is given it in every run";
    const dated = 'it names a day relative to today';
    const why = connected();
    const refused = [tally('memory_propose', 0, 0, 2, 1), tally('goals_read', 1, 0, 0, 0)];
    replay(why.transport, [summary(4, true, refused, 1, 0, [{ tool: 'memory_propose', reason: kept }, { tool: 'memory_propose', reason: dated }])]);
    const [proposed, read] = why.adapter.getSnapshot().threads[0].lanes[0].rows;
    assert.equal(proposed.subtitle, `2 refused · 1 failed: ${kept}; ${dated}`);
    assert.equal(proposed.report, `Asked to remember something: 2 refused · 1 failed. Why, as Hatchling said it: ${kept}; ${dated}. Hatchling counted each use as it answered it, never from what the agent said.`);
    assert.deepEqual([read.subtitle, read.report], ['1 done', 'Read your goals: 1 done. Hatchling counted each use as it answered it, never from what the agent said.']);
});
test('interrupted and partial render distinctly from failure and success; the existing two are unchanged', () => {
    // The pre- rendering, which the e2e suites and screenshots pin.
    assert.deepEqual(stepOutcome('success'), { mark: 'success', icon: 'check', reportIcon: 'check', sentence: null });
    assert.deepEqual(stepOutcome('failed'), { mark: 'failed', icon: 'close', reportIcon: 'warning', sentence: 'This step failed. The overall task has a separate verdict.' });
    const interrupted = stepOutcome('interrupted');
    const partial = stepOutcome('partial');
    assert.deepEqual([interrupted.mark, interrupted.icon, interrupted.reportIcon], ['interrupted', 'stop', 'stop']);
    assert.match(interrupted.sentence, /stopped before it finished\. Being stopped is not a failure/);
    assert.deepEqual([partial.mark, partial.icon], ['partial', 'warning']);
    assert.match(partial.sentence, /only part of its work/);
    const all = ['success', 'failed', 'interrupted', 'partial'].map(stepOutcome);
    assert.equal(new Set(all.map(item => item.mark)).size, 4);
    assert.equal(new Set(all.map(item => item.icon)).size, 4, 'each status has its own timeline mark');
    assert.equal(new Set(all.map(item => item.sentence)).size, 4);
});
test('replays apply once: a duplicate changes nothing, and a reconnect resumes after the last event', async () => {
    const { transport, adapter } = connected();
    replay(transport);
    const before = adapter.getSnapshot();
    replay(transport);
    assert.equal(adapter.getSnapshot(), before, 'duplicates publish nothing');
    transport.drop('Wi-Fi dropped.');
    assert.deepEqual(adapter.chatSession.getSnapshot().connection, { kind: 'reconnecting', detail: 'Wi-Fi dropped. The app is trying again.' });
    await adapter.chatSession.reconnect();
    assert.equal(transport.connects, 2);
    await adapter.chatSession.reconnect();
    assert.equal(transport.connects, 3, 'pressed again while it opens: tried afresh (#844)');
    transport.open();
    transport.deliver({ ...SAMPLE_WELCOME, kept_to: SAMPLE_EVENTS.length });
    // From just before the request that waits, so that it's known whether it still does.
    assert.deepEqual(transport.sent.findLast(frame => frame.type === 'subscribe'), { type: 'subscribe', after_seq: 13 });
    replay(transport);
    assert.equal(adapter.getSnapshot().messages.length, before.messages.length);
});
/** A request that waits, as the broker offers it: until `until`, when it has a time. */
const asked = (seq, id, { revision = 1, second = seq, until = null } = {}) => sampleEvent(seq, second, { kind: 'confirmation', grant_key: null, scopes: ['once'], confirmation_id: id, revision, chat_id: 'main', summary: `About ${id}`, expires_at: until, digest: 'digest', fields: [] });
const said = (seq, second = seq) => sampleEvent(seq, second, { kind: 'activity', state: 'success', event: { event: 'run_interrupted', lost: 0, event_id: `e${seq}`, run_id: 'r', ts: sampleTime(second) } });
/** Connects again, and says what the app asked to begin from. */
/** Over a new connection, of a broker whose newest event for the app is `kept_to`: more than any test says, when it isn't told. */
const again = async (transport, adapter, kept_to = 1e9) => {
    transport.drop();
    await adapter.chatSession.reconnect();
    transport.open();
    transport.deliver({ ...SAMPLE_WELCOME, ...kept_to === null ? {} : { kept_to } });
    return transport.sent.filter(frame => frame.type === 'subscribe').at(-1).after_seq;
};
/** Each request, as it stands and with the doubt there is of it. */
const stands = adapter => Object.fromEntries(adapter.taskApprovals.getSnapshot().map(item => [item.id, [item.status, item.doubt]]));
const press = async (transport, adapter, id, result) => {
    const card = adapter.taskApprovals.getSnapshot().find(item => item.id === id);
    const answered = adapter.taskApprovals.respond({ id: `press-${transport.sent.length}`, requestId: id, revision: card.revision, decision: 'once' });
    if (result !== undefined)
        answer(transport, transport.last().request_id, result);
    return answered;
};
/** Both clocks, moved by hand: the page's count of time and this device's. */
const clocks = t => {
    let now = 1000;
    t.mock.method(performance, 'now', () => now);
    t.mock.timers.enable({ apis: ['Date'], now: Date.parse(sampleTime(0)) });
    return {
        /** Both go on. */
        pass: ms => { now += ms; t.mock.timers.setTime(Date.now() + ms); },
        /** This device's is set to `second`. */
        device: second => { t.mock.timers.setTime(Date.parse(sampleTime(second))); },
    };
};
test('a request the broker may still hold stays, with a word of it when the app missed a stretch', async () => {
    const { transport, adapter } = connected();
    for (const event of [said(1), asked(2, 'old'), asked(3, 'two'), asked(4, 'old', { revision: 2 }), said(5)])
        transport.deliver(event);
    assert.deepEqual(stands(adapter), { two: ['pending', undefined], old: ['pending', undefined] });
    assert.equal(await again(transport, adapter), 2, 'from just before the one asked first, as it is now');
    assert.deepEqual(stands(adapter), { two: ['pending', undefined], old: ['pending', undefined] }, 'nothing was said of them yet');
    // One is offered again. The other isn't, and what came after it is.
    let told = 0;
    adapter.taskApprovals.subscribe(() => { told++; });
    transport.deliver(asked(3, 'two'));
    told = 0;
    transport.deliver(asked(3, 'two'));
    assert.equal(told, 0, 'a duplicate that changes nothing');
    assert.deepEqual([stands(adapter)['old'], stands(adapter)['two']], [['pending', undefined], ['pending', undefined]]);
    transport.deliver(said(5));
    assert.deepEqual([stands(adapter), told], [{ two: ['pending', undefined], old: ['pending', 'missed'] }, 1]);
    // More than 4,096 events went by: a broker that started again looks the same, so neither is let go.
    assert.equal(await again(transport, adapter), 2);
    transport.deliver(said(5000));
    assert.deepEqual(stands(adapter), { two: ['pending', 'missed'], old: ['pending', 'missed'] });
    // Held after all: said again, over this connection or a later one.
    transport.deliver(asked(5001, 'two'));
    assert.equal(await again(transport, adapter), 2);
    assert.deepEqual(stands(adapter), { two: ['pending', undefined], old: ['pending', 'missed'] }, 'a new connection takes no doubt away by itself');
    transport.deliver(asked(4, 'old', { revision: 2 }));
    transport.deliver(asked(5002, 'new'));
    assert.deepEqual(stands(adapter), { new: ['pending', undefined], two: ['pending', 'missed'], old: ['pending', undefined] });
    // A press on it reaches the broker, which has the last word: it's taken, or there's nothing to take.
    const taken = await press(transport, adapter, 'two', { result: 'decided', confirmation_id: 'two', decision: 'approve' });
    assert.equal(taken.state, 'accepted');
    const refused = await press(transport, adapter, 'old', { result: 'decision_rejected', confirmation_id: 'old', reason: 'unknown' });
    assert.deepEqual([refused.state, stands(adapter)['old']], ['rejected', ['cancelled', undefined]]);
});
test('one event dated ahead of the clock hides no request, held or asked after it', async (t) => {
    const { pass, device } = clocks(t);
    const { transport, adapter } = connected();
    transport.deliver(asked(1, 'ten', { until: sampleTime(600) }));
    transport.deliver(said(2, 3600));
    transport.deliver(asked(3, 'fresh', { second: 3, until: sampleTime(603) }));
    assert.deepEqual(stands(adapter), { fresh: ['pending', undefined], ten: ['pending', undefined] });
    // The broker says when one's time is over, for as long as it's there to.
    pass(3600000);
    assert.deepEqual(stands(adapter), { fresh: ['pending', undefined], ten: ['pending', undefined] });
    // Nor without the connection, when that event was the last: this device's clock doesn't say so too.
    transport.deliver(said(4, 90000));
    device(300);
    transport.drop();
    assert.deepEqual(stands(adapter), { fresh: ['pending', 'late'], ten: ['pending', 'late'] });
    // Nor by this device's alone: the newest event's is the one that counts, not the latest there was.
    await again(transport, adapter);
    transport.deliver(said(5, 5));
    transport.drop();
    device(90000);
    assert.deepEqual(stands(adapter)['ten'], ['pending', 'missed']);
});
test('without the broker, a request says that its time ran out, and goes when both clocks are well past it', async (t) => {
    const { pass } = clocks(t);
    const { transport, adapter } = connected();
    const waits = transport.waits.length;
    // Beside the app's own try again.
    const live = () => transport.waits.slice(waits).filter(wait => wait.live && !PAUSES_MS.includes(wait.ms));
    transport.deliver(asked(1, 'first', { second: 0, until: sampleTime(600) }));
    transport.deliver(asked(2, 'long', { second: 0, until: sampleTime(3 * 86400) }));
    transport.deliver(asked(3, 'ever', { second: 0 }));
    transport.deliver(asked(4, 'odd', { second: 0, until: 'never' }));
    transport.deliver({ ...said(5), ts: 'now' });
    assert.deepEqual(live(), [], 'the broker says when, while it’s there');
    transport.drop();
    let told = 0;
    adapter.taskApprovals.subscribe(() => { told++; });
    /** The one wait there is comes due. */
    const due = () => {
        const [wait] = live();
        assert.equal(live().length, 1);
        wait.live = false;
        pass(wait.ms);
        told = 0;
        wait.run();
        assert.equal(told, 1, 'the cards are drawn again');
        return wait.ms;
    };
    assert.equal(due(), 600000);
    assert.deepEqual(stands(adapter), { odd: ['pending', undefined], ever: ['pending', undefined], long: ['pending', undefined], first: ['pending', 'late'] });
    assert.equal(due(), 300000);
    assert.deepEqual(stands(adapter)['first'], ['expired', undefined]);
    assert.equal(due(), 86400000, 'a day at a time, for the next');
    // The broker is there again, and holds it: it's what it says that counts.
    await again(transport, adapter);
    transport.deliver(asked(1, 'first', { second: 0, until: sampleTime(600) }));
    assert.deepEqual(stands(adapter)['first'], ['pending', undefined]);
    // One it may have forgotten goes by the clocks too.
    transport.deliver(said(6, 90000));
    pass(3 * 86400000);
    assert.deepEqual(stands(adapter), { odd: ['pending', 'missed'], ever: ['pending', 'missed'], long: ['expired', undefined], first: ['pending', undefined] });
    transport.deliver(sampleEvent(7, 90000, { kind: 'confirmation_closed', confirmation_id: 'first', revision: 1, reason: 'expired' }));
    assert.deepEqual(stands(adapter)['first'], ['expired', undefined]);
});
test('an answer on its way as the broker went: the decision it kept is the last word on the card', async () => {
    const { transport, adapter } = connected();
    transport.deliver(asked(1, 'taken'));
    transport.deliver(asked(2, 'lost'));
    const decisions = records => answer(transport, transport.sent.filter(frame => frame.action?.action === 'list_decisions').at(-1).request_id, { result: 'decisions', decisions: records });
    const [taken, lost] = [press(transport, adapter, 'taken'), press(transport, adapter, 'lost')];
    transport.drop();
    assert.deepEqual([(await taken).state, (await lost).state], ['unknown', 'unknown']);
    await again(transport, adapter);
    transport.deliver(said(5000));
    assert.deepEqual(stands(adapter), { lost: ['pending', 'missed'], taken: ['pending', 'missed'] });
    decisions([{ confirmation_id: 'taken', decision: 'approve', decided_at: sampleTime(3), summary: 'About taken', fields: [] }]);
    await flush();
    assert.deepEqual(stands(adapter), { lost: ['pending', 'missed'], taken: ['allowed-once', undefined] });
    // Asked about, one the broker kept no decision on can be answered anew; one it did can't, nor when it doesn't say.
    const check = async (id, records) => {
        const said = adapter.taskApprovals.refresh(id);
        if (records === null)
            answer(transport, transport.last().request_id, { result: 'refused', reason: 'unavailable' });
        else
            decisions(records);
        return said;
    };
    const kept = { confirmation_id: 'lost', decision: 'deny', decided_at: sampleTime(4), summary: 'About lost', fields: [] };
    assert.equal(await check('lost', null), undefined);
    assert.equal(await check('lost', []), 'unanswered');
    const onItsWay = press(transport, adapter, 'lost');
    assert.equal(await check('lost', []), undefined, 'an answer to it is on its way');
    assert.equal(await check('lost', [kept]), undefined);
    assert.deepEqual(stands(adapter)['lost'], ['denied', undefined]);
    transport.drop();
    await onItsWay;
});
test('with no record of an answer that may still be on its way over the connection before, one more may be given, and only one counts', async () => {
    const { transport, adapter } = connected();
    transport.deliver(asked(1, 'late'));
    const review = new ApprovalReview(adapter.taskApprovals, () => { });
    const [card] = review.pending();
    const first = review.respond(card, 'once');
    await flush();
    transport.drop();
    await first;
    await again(transport, adapter);
    transport.deliver(asked(1, 'late'));
    const checked = review.check('late');
    await flush();
    answer(transport, transport.sent.filter(frame => frame.action?.action === 'list_decisions').at(-1).request_id, { result: 'decisions', decisions: [] });
    await checked;
    assert.equal(review.state('late').detail, 'Hatchling has no record of your answer. If you answer again, only one counts.');
    const asksOf = ({ sent }) => sent.filter(frame => frame.action?.action === 'list_decisions').length, asks = asksOf(transport);
    // Answered again, the other way; the first gets there before it.
    const second = review.respond(review.pending()[0], 'deny');
    await flush();
    const press = transport.sent.filter(frame => frame.action?.action === 'decide').at(-1);
    transport.deliver(sampleEvent(2, 2, { kind: 'confirmation_decided', confirmation_id: 'late', revision: 1, decision: 'approve' }));
    answer(transport, press.request_id, { result: 'decision_rejected', confirmation_id: 'late', reason: 'already_decided' });
    await second;
    assert.deepEqual([stands(adapter)['late'], review.state('late')], [['allowed-once', undefined], undefined], 'the card says which');
    assert.deepEqual(review.notices().map(({ isDecided, known }) => [isDecided, known]), [[true, 'allowed-once']], 'and so does what’s said of the second answer');
    assert.equal(asksOf(transport), asks, 'nothing more to ask');
    review.dispose();
});
test('a request that isn’t offered again is in doubt once all that was kept is in, also when none of it is newer: a broker that started again, with lower numbers or without a word', async () => {
    for (const [words, waits] of [[[], ['gone']], [[said(1), asked(2, 'lower')], ['gone', 'lower']]]) {
        const { transport, adapter } = connected();
        const [doubted, held] = [['pending', 'missed'], ['pending', undefined]];
        const now = gone => Object.fromEntries(waits.map(id => [id, id === 'gone' ? gone : held]));
        transport.deliver(asked(1000, 'gone'));
        // Its numbers are others: all of it is asked for.
        assert.equal(await again(transport, adapter, words.length || null), null);
        for (const event of words) {
            assert.deepEqual(stands(adapter)['gone'], held, 'more may come');
            transport.deliver(event);
        }
        assert.deepEqual(stands(adapter), now(doubted));
        // It stays in doubt while the connection is lost, and is held as soon as it's offered, by whatever number.
        transport.drop();
        assert.deepEqual(stands(adapter), now(doubted));
        await again(transport, adapter);
        transport.deliver(asked(5, 'gone'));
        transport.deliver(said(6));
        assert.deepEqual(stands(adapter)['gone'], held, 'offered, it’s held');
        // From then on that number is its own.
        assert.equal(await again(transport, adapter), words.length === 0 ? 4 : 1);
        transport.deliver(said(7));
        assert.deepEqual(stands(adapter)['gone'], doubted);
    }
});
test('an offer of a request as it was before doesn’t say it’s held, in the numbers it’s from or in others', async () => {
    for (const kept_to of [9, 4]) {
        const { transport, adapter } = connected();
        transport.deliver(asked(5, 'one', { revision: 2 }));
        await again(transport, adapter, kept_to);
        transport.deliver(asked(3, 'one', { revision: 1 }));
        assert.deepEqual(stands(adapter)['one'], ['pending', undefined], 'more may come');
        transport.deliver(said(kept_to));
        assert.deepEqual(stands(adapter)['one'], ['pending', 'missed']);
    }
});
test('a chat is empty only once what was kept has come, and stays read when the connection goes', () => {
    const transport = new FakeTransport();
    const adapter = new LiveAdapter(transport, 'test-ui');
    const read = () => adapter.chatSession.caughtUp();
    assert.equal(read(), false);
    transport.open();
    transport.deliver({ ...SAMPLE_WELCOME, kept_to: 1e9 });
    assert.equal(read(), false, 'connected, but not all here');
    transport.deliver(said(1e9));
    assert.equal(read(), true);
    transport.drop();
    assert.equal(read(), true, 'what came is here still');
});
test('what a call waits for is told of each connection anew, and the page is drawn once it’s there', () => {
    const transport = new FakeTransport();
    const adapter = new LiveAdapter(transport, 'test-ui');
    const drawn = [];
    adapter.subscribe(() => drawn.push(adapter.inbox.caughtUp()));
    for (const newest of [1e9, 2e9]) {
        if (newest > 1e9)
            void adapter.chatSession.reconnect();
        transport.open();
        transport.deliver({ ...SAMPLE_WELCOME, kept_to: newest });
        assert.equal(drawn.at(-1), false, 'connected, and something was missed');
        transport.deliver(said(newest));
        assert.equal(drawn.at(-1), true);
        transport.drop();
        assert.equal(drawn.at(-1), false);
    }
});
/** A time, in the samples' seconds. */
const second = time => time === null ? null : (time - Date.parse(sampleTime(0))) / 1000;
test('Hatchling’s clock is known by what comes as it happens, and not by what was kept, nor once the device slept', async (t) => {
    const { pass, device } = clocks(t);
    const transport = new FakeTransport(), client = new LiveClient(transport, 'raw', () => undefined);
    void client.connect();
    transport.open();
    transport.deliver({ ...SAMPLE_WELCOME, kept_to: 1 });
    // This device's clock is a minute ahead of it, all along.
    device(60);
    transport.deliver(said(1, -30));
    assert.deepEqual([second(client.time()), second(client.clock())], [null, -30], 'it’s old, however new it seems');
    pass(2000);
    assert.equal(client.time(), null);
    transport.deliver(said(2, 2));
    assert.equal(second(client.time()), 2);
    pass(3000);
    assert.equal(second(client.time()), 5);
    // Gone and back without a word of it, the count goes on.
    transport.drop();
    assert.equal(second(client.time()), 5);
    // Its clock goes on in its sleep, and the page's count may not: neither says how long that was. A little is no sleep.
    device(65 + 10);
    assert.equal(second(client.time()), 5);
    device(65 + 11);
    assert.equal(client.time(), null);
    device(65 - 11);
    assert.equal(client.time(), null);
    // Connected again, Hatchling may have another clock: it's known once something happens.
    device(65);
    assert.equal(second(client.time()), 5);
    void client.connect();
    transport.open();
    transport.deliver({ ...SAMPLE_WELCOME, kept_to: 3 });
    assert.equal(client.time(), null);
    pass(2000);
    assert.deepEqual([client.time(), second(client.clock())], [null, 7]);
    // What was missed meanwhile is no news of what time it is now.
    transport.deliver(said(3, 6));
    assert.deepEqual([client.time(), second(client.clock())], [null, 6]);
    transport.deliver(said(4, 8));
    assert.equal(second(client.time()), 8);
});
test('what is still to come of what was kept is old, though it isn’t waited for any more', async (t) => {
    const { pass } = clocks(t);
    const transport = new FakeTransport(), client = new LiveClient(transport, 'raw', () => undefined);
    void client.connect();
    transport.open();
    transport.deliver({ ...SAMPLE_WELCOME, kept_to: 3 });
    transport.deliver(said(1, -50));
    pass(LATE_MS);
    transport.late();
    assert.equal(client.caughtUp(), true);
    // As near as one that was only held up on its way, so its time alone doesn't tell.
    transport.deliver(said(2, -40));
    assert.deepEqual([client.time(), second(client.clock())], [null, -40]);
    pass(1000);
    transport.deliver(said(3, -39));
    assert.equal(client.time(), null, 'the newest of them');
    transport.deliver(said(4, 9));
    assert.equal(second(client.time()), 9);
});
test('the first after what was kept comes as it happens, whether the newest of that came or not', async (t) => {
    clocks(t);
    for (const [kept_to, came] of [[2, [1, 2]], [2, [1]], [2, []]]) {
        const transport = new FakeTransport(), client = new LiveClient(transport, 'raw', () => undefined);
        void client.connect();
        transport.open();
        transport.deliver({ ...SAMPLE_WELCOME, kept_to });
        for (const seq of came) {
            transport.deliver(said(seq, -5));
            assert.equal(client.time(), null);
        }
        transport.deliver(said(3, -1));
        assert.equal(second(client.time()), -1, came.join());
    }
});
test('from a broker that kept nothing, or names nothing it kept, whatever comes is as it happens', async (t) => {
    clocks(t);
    for (const none of [{}, { kept_to: null }]) {
        const transport = new FakeTransport(), client = new LiveClient(transport, 'raw', () => undefined);
        void client.connect();
        transport.open();
        transport.deliver({ ...SAMPLE_WELCOME, ...none });
        assert.deepEqual([client.caughtUp(), client.time()], [true, null]);
        transport.deliver(said(1, -1));
        assert.equal(second(client.time()), -1);
    }
});
test('whether all that was kept is here isn’t known till it has come, over each connection, and is no once it’s waited for no more', () => {
    const { transport, adapter } = connected();
    const isAllIn = () => adapter.chatSession.isAllIn();
    assert.equal(isAllIn(), true, 'nothing was');
    transport.drop();
    assert.equal(isAllIn(), null);
    for (const isLate of [false, true]) {
        void adapter.chatSession.reconnect();
        transport.open();
        transport.deliver({ ...SAMPLE_WELCOME, kept_to: 1e9 + Number(isLate) });
        assert.equal(isAllIn(), null, 'on its way');
        if (isLate)
            transport.lates().at(-1).run();
        else
            transport.deliver(said(1e9));
        assert.equal(isAllIn(), !isLate);
        transport.drop();
    }
});
test('what waits is all known once the newest that was kept has come over this connection, or isn’t waited for any more', async () => {
    const { transport, adapter } = connected();
    const known = () => adapter.taskApprovals.caughtUp();
    assert.equal(known(), true, 'nothing was kept');
    let told = 0;
    adapter.taskApprovals.subscribe(() => { told++; });
    await again(transport, adapter, 2);
    transport.deliver(said(1, 5));
    assert.equal(known(), false);
    told = 0;
    transport.deliver(said(2, 6));
    assert.deepEqual([known(), told, transport.lates().length], [true, 1, 0]);
    // Had before, it's known at once, but for one that waits: whether it still does is asked.
    await again(transport, adapter, 2);
    assert.equal(known(), true);
    transport.deliver(asked(3, 'one'));
    transport.deliver(said(4));
    await again(transport, adapter, 4);
    assert.equal(known(), false);
    transport.deliver(asked(3, 'one'));
    assert.equal(known(), false);
    told = 0;
    transport.deliver(said(4));
    assert.deepEqual([known(), told], [true, 1], 'had before, it says so too');
    // One the broker let go of meanwhile never comes.
    await again(transport, adapter, 9);
    assert.equal(known(), false, 'not over a new connection');
    assert.equal(transport.lates().length, 1);
    told = 0;
    transport.late();
    assert.deepEqual([known(), told, stands(adapter)['one']], [true, 1, ['pending', 'missed']]);
    transport.drop();
    assert.equal(known(), false);
    // The bound goes with its connection.
    await again(transport, adapter, 9);
    transport.drop();
    assert.equal(transport.lates().length, 0);
});
test('the wait for what was kept begins again with each of it that comes, however long it all takes', async () => {
    const { transport, adapter } = connected();
    await again(transport, adapter, 3);
    const [first] = transport.lates();
    transport.deliver(said(1));
    assert.equal(first.live, false, 'more is coming');
    assert.equal(transport.lates().length, 1);
    transport.deliver(said(2));
    assert.equal(transport.lates().length, 1);
    assert.equal(adapter.taskApprovals.caughtUp(), false);
    transport.deliver(said(3));
    assert.deepEqual([adapter.taskApprovals.caughtUp(), transport.lates().length], [true, 0]);
    transport.deliver(said(4));
    assert.equal(transport.lates().length, 0, 'nothing is waited for any more');
});
test('who hears that the connection is open hears whether anything more is to come', async () => {
    const { transport, adapter } = connected();
    transport.deliver(said(2));
    let known;
    adapter.taskApprovals.subscribe(() => { known = adapter.taskApprovals.caughtUp(); });
    await again(transport, adapter, 2);
    assert.equal(known, true);
});
test('a new connection begins from the oldest request that waits, not the newest', async () => {
    const { transport, adapter } = connected();
    transport.deliver(asked(2, 'one'));
    transport.deliver(asked(3, 'two'));
    transport.deliver(said(5));
    assert.equal(await again(transport, adapter), 1);
});
test('a request said again under a number had before is told of, once', async () => {
    const { transport, adapter } = connected();
    transport.deliver(asked(2, 'one'));
    transport.deliver(asked(3, 'two'));
    transport.deliver(said(5));
    await again(transport, adapter, 9);
    transport.deliver(asked(3, 'two'));
    assert.deepEqual(stands(adapter), { one: ['pending', 'missed'], two: ['pending', undefined] });
    let told = 0;
    adapter.taskApprovals.subscribe(() => { told++; });
    transport.deliver(asked(2, 'one'));
    assert.deepEqual([stands(adapter)['one'], told], [['pending', undefined], 1]);
    transport.deliver(asked(2, 'one'));
    assert.equal(told, 1, 'nothing new');
});
test('numbers that began anew are gone through once, though a request from before them is gone', async () => {
    const { transport, adapter } = connected();
    transport.deliver(asked(5, 'one'));
    assert.equal(await again(transport, adapter, 2), null);
    transport.deliver(said(1));
    transport.deliver(said(2));
    assert.deepEqual(stands(adapter)['one'], ['pending', 'missed']);
    assert.equal(await again(transport, adapter, 2), 2);
    assert.deepEqual([adapter.taskApprovals.caughtUp(), stands(adapter)['one']], [true, ['pending', 'missed']]);
});
test('what happened has the schedules’ names and the Feed page’s posts, and is read once each list is', async () => {
    const { transport, adapter } = connected();
    const answered = async (kind, result) => {
        const sent = transport.sent.filter(frame => frame.type === 'action' && (kind === 'manage_chats' ? frame.action.action : frame.action.op?.op ?? frame.action.action) === kind && (kind !== 'list' || frame.action.action === 'manage_schedule')).at(-1);
        answer(transport, sent.request_id, result);
        await flush();
    };
    const schedules = async (list) => {
        await answered('list', { result: 'schedule', outcome: list });
        await answered('list-parked', { result: 'schedule', outcome: { result: 'parked', parked: [] } });
        await answered('list-held-hooks', { result: 'schedule', outcome: { result: 'held-hooks', hooks: [] } });
    };
    const daily = { id: 's1', kind: 'task', when: { every: 'cron', expr: '0 8 * * *', tz: 'UTC' }, channel: 'local', grants: [], next_due: 1790000000, task: 'Water the plants' };
    const read = () => adapter.happenings.read();
    const chats = () => answered('manage_chats', { result: 'refused', reason: 'not_granted' });
    const files = () => answered('list_library', { result: 'library', files: [], folders: [], removed: [], standing: { files: 0, file_limit: 1, bytes: 0, byte_limit: 1, given: 0, given_limit: 1, off: false, files_in_all: 0, files_in_all_limit: 1, read: 0, read_limit: 1, conversation: 0 } });
    const posts = () => answered('read_feed', { result: 'feed', posts: [{ post_id: 'p1', written_at: sampleTime(5), text: 'A title\n\nAnd more.' }] });
    await files();
    await posts();
    assert.equal(read(), false, 'not without the schedules');
    /** The last of what was kept comes. */
    const allIn = () => { transport.deliver(sampleEvent(2, 1, { kind: 'agent_step', tool: null, tokens: 40 })); };
    await again(transport, adapter, 2);
    await files();
    await posts();
    transport.deliver(sampleEvent(1, 1, { kind: 'schedule', outcome: 'completed', schedule_id: 's1' }));
    assert.equal(adapter.happenings.items().at(-1).detail, 'Hatchling hasn’t read its name yet.');
    await schedules({ result: 'listed', schedules: [daily] });
    await posts();
    assert.equal(read(), false, 'nor before what the broker kept is in');
    allIn();
    assert.equal(read(), false, 'nor before it’s known which chats there are');
    await chats();
    assert.equal(read(), true);
    assert.deepEqual(adapter.happenings.items().map(({ title, detail }) => [title, detail]), [['A new post in your feed', 'A title'], ['Scheduled work ran', 'Water the plants']]);
    // Over a new connection nothing is read until it's read again.
    await again(transport, adapter, 3);
    await chats();
    assert.equal(read(), false);
    assert.equal(adapter.happenings.items().length, 2, 'what it last said stays');
    await files();
    assert.equal(read(), false);
    await posts();
    assert.equal(read(), false);
    await schedules({ result: 'schedule-error' });
    assert.equal(read(), false);
    transport.deliver(sampleEvent(3, 1, { kind: 'agent_step', tool: null, tokens: 40 }));
    assert.deepEqual([read(), adapter.happenings.missing()], [true, ['your schedules']]);
    // Whichever list comes last is waited for.
    for (const [first, next, last] of [[chats, files, posts], [chats, posts, files], [files, posts, chats]]) {
        await again(transport, adapter, 3);
        await schedules({ result: 'listed', schedules: [daily] });
        await first();
        await next();
        assert.equal(read(), false);
        await last();
        assert.equal(read(), true);
    }
    // On a first visit, what's still to come of what was kept is no news, though it's waited for no more.
    await again(transport, adapter, 9);
    await chats();
    await schedules({ result: 'listed', schedules: [daily] });
    await files();
    await posts();
    transport.late();
    assert.equal(read(), true);
    adapter.happenings.shown();
    transport.deliver(said(4, 30));
    assert.equal(adapter.happenings.waiting(), false);
    transport.deliver(said(9, 31));
    adapter.happenings.shown();
    assert.equal(adapter.happenings.waiting(), false);
    transport.deliver(said(10, 32));
    assert.equal(adapter.happenings.waiting(), true);
});
test('Hatchling’s own word has what waits on the Memory page read again, though a read is under way', async () => {
    const { transport } = connected();
    const reads = () => transport.sent.filter(frame => frame.action?.action === 'manage_review').length;
    assert.equal(reads(), 1);
    transport.deliver(sampleEvent(1, 1, { kind: 'chat_message', chat_id: 'local', message_id: 'm1', author: 'system', text: 'It waits for you.' }));
    assert.equal(reads(), 2, 'that read may have begun before it');
});
test('scheduled work: made with the welcome\'s grants, listed, removed, and what isn\'t there yet said plainly', async () => {
    const transport = new FakeTransport();
    const adapter = new LiveAdapter(transport, 'test-ui');
    const local = { grant: 'channel-send', channel: 'local' };
    transport.open();
    transport.deliver({ ...SAMPLE_WELCOME, grants: [local] });
    const last = op => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'manage_schedule' && frame.action.op.op === op).at(-1);
    // Each refresh asks for the schedules, then for what was kept for the owner, then for the hooks on hold.
    const lists = async (schedules) => {
        answer(transport, last('list').request_id, { result: 'schedule', outcome: { result: 'listed', schedules } });
        await flush();
        answer(transport, last('list-parked').request_id, { result: 'schedule', outcome: { result: 'parked', parked: [] } });
        await flush();
        answer(transport, last('list-held-hooks').request_id, { result: 'schedule', outcome: { result: 'held-hooks', hooks: [] } });
        await flush();
    };
    await lists([]);
    assert.deepEqual(adapter.getSnapshot().jobs, []);
    const creating = adapter.execute({ type: 'job.create', title: 'Stretch', kind: 'time', schedule: 'weekdays 08:00', recurring: true, source: '', event: '' });
    const create = transport.last();
    assert.deepEqual(create.action, { action: 'manage_schedule', op: { op: 'create', when: { every: 'cron', expr: '0 8 * * 1-5', tz: 'UTC' }, task: 'Stretch', grants: [local], channel: 'local' } });
    answer(transport, create.request_id, { result: 'schedule', outcome: { result: 'created', id: 'sch-1' } });
    await flush();
    await lists([{ id: 'sch-1', kind: 'task', when: create.action.op.when, channel: 'local', grants: [local], next_due: 1790000000, task: 'Stretch' }]);
    assert.deepEqual(await creating, { ok: true, message: 'Scheduled. Its results arrive in this chat.', id: 'sch-1' });
    const [job] = adapter.getSnapshot().jobs;
    assert.deepEqual([job.id, job.title, job.schedule, job.limit], ['sch-1', 'Stretch', 'Weekdays at 08:00 (UTC)', 'May post in this chat']);
    // Watching a source isn't there yet; nothing is sent for it.
    const sent = transport.sent.length;
    const hook = await adapter.execute({ type: 'job.create', title: 'x', kind: 'hook', schedule: 'when it arrives', recurring: false, source: 'GitHub', event: 'New message' });
    assert.equal(hook.ok, false);
    assert.match(hook.message, /at a time instead/);
    // What the agent's side could ask as a Command never changes one: that's the owner's, on its page.
    const update = await adapter.execute({ type: 'job.update', id: 'sch-1', title: 'x', kind: 'time', schedule: 'daily 08:00', recurring: true, source: '', event: '' });
    assert.equal(update.ok, false);
    assert.match(update.message, /^Only you change a schedule/);
    for (const command of [{ type: 'job.toggle', id: 'sch-1' }, { type: 'job.run', id: 'sch-1' }]) {
        const result = await adapter.execute(command);
        assert.equal(result.ok, false, command.type);
        assert.match(result.message, /Remove it/, command.type);
    }
    assert.equal(transport.sent.length, sent, 'nothing sent for what isn\'t there');
    const saving = adapter.scheduleEdits.editing('sch-1').save({ task: 'Stretch twice', when: 'weekdays 08:00', channel: 'local' });
    const change = transport.last();
    const was = { when: create.action.op.when, task: 'Stretch', channel: 'local' };
    assert.deepEqual(change.action, { action: 'change_schedule', id: 'sch-1', was, to: { ...was, task: 'Stretch twice' } });
    answer(transport, change.request_id, { result: 'schedule_change', outcome: { result: 'changed', owed: false } });
    await flush();
    await lists([{ id: 'sch-1', kind: 'task', when: create.action.op.when, channel: 'local', grants: [local], next_due: 1790000000, task: 'Stretch twice' }]);
    assert.deepEqual(await saving, { ok: true, message: 'Changed.' });
    assert.equal(adapter.getSnapshot().jobs[0].title, 'Stretch twice');
    const marking = adapter.attention.keepRunning('sch-1', true);
    const mark = transport.last();
    assert.deepEqual(mark.action, { action: 'manage_schedule', op: { op: 'keep-running', id: 'sch-1', on: true } });
    answer(transport, mark.request_id, { result: 'schedule', outcome: { result: 'keeps-running', on: true } });
    await flush();
    await lists([]);
    assert.equal((await marking).ok, true);
    const removing = adapter.execute({ type: 'job.delete', id: 'sch-1' });
    const cancel = transport.last();
    assert.deepEqual(cancel.action, { action: 'manage_schedule', op: { op: 'cancel', id: 'sch-1' } });
    answer(transport, cancel.request_id, { result: 'schedule', outcome: { result: 'cancelled' } });
    await flush();
    await lists([]);
    assert.deepEqual(await removing, { ok: true, message: 'Removed. It won’t run again.' });
    assert.deepEqual(adapter.getSnapshot().jobs, []);
    assert.equal(adapter.attention.items().length, 0, 'nothing needs the owner');
});
test('the Feed page: its prompt is a daily schedule that posts there, a post now is a one-off of it, and a run that ends reads it again', async () => {
    const transport = new FakeTransport();
    const adapter = new LiveAdapter(transport, 'test-ui');
    const model = { grant: 'egress', destination: 'localhost:11434' };
    const page = { grant: 'channel-send', channel: 'feed' };
    transport.open();
    transport.deliver({ ...SAMPLE_WELCOME, grants: [model, { grant: 'channel-send', channel: 'local' }] });
    const last = (action, op) => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === action && (op === undefined || frame.action.op.op === op)).at(-1);
    const lists = async (schedules) => {
        answer(transport, last('manage_schedule', 'list').request_id, { result: 'schedule', outcome: { result: 'listed', schedules } });
        await flush();
        answer(transport, last('manage_schedule', 'list-parked').request_id, { result: 'schedule', outcome: { result: 'parked', parked: [] } });
        await flush();
        answer(transport, last('manage_schedule', 'list-held-hooks').request_id, { result: 'schedule', outcome: { result: 'held-hooks', hooks: [] } });
        await flush();
    };
    const made = async (id) => {
        answer(transport, transport.last().request_id, { result: 'schedule', outcome: { result: 'created', id } });
        await flush();
    };
    await lists([]);
    answer(transport, last('read_feed').request_id, { result: 'feed', posts: [{ post_id: 'post-1', written_at: '2026-11-04T13:30:00Z', text: 'Your Tuesday\nTwo goals moved.' }] });
    await flush();
    assert.deepEqual(adapter.getSnapshot().posts.map(post => [post.id, post.title, post.body]), [['post-1', 'Your Tuesday', 'Two goals moved.']]);
    assert.deepEqual(adapter.feed.current(), { kind: 'read', schedules: 'read', setup: null, writing: false });
    // Until a time is picked, the prompt's post is written at 08:30.
    const saving = adapter.execute({ type: 'feed.prompt', text: 'What moved.' });
    const create = transport.last();
    assert.deepEqual(create.action.op, { op: 'create', when: { every: 'cron', expr: '30 8 * * *', tz: 'UTC' }, task: 'What moved.', grants: [model, page], channel: 'feed' });
    await made('sch-1');
    const daily = { id: 'sch-1', kind: 'task', when: create.action.op.when, channel: 'feed', grants: [model, page], next_due: 1790000000, task: 'What moved.' };
    await lists([daily]);
    assert.deepEqual(await saving, { ok: true, message: 'Saved. Hatchling writes your post every day at 08:30.' });
    assert.equal(adapter.getSnapshot().jobs[0].limit, 'May reach localhost:11434, post on your Feed page');
    // Saved again, it keeps its time, and the new one replaces the old.
    const again = adapter.execute({ type: 'feed.prompt', text: 'Shorter.' });
    assert.equal(transport.last().action.op.when.expr, '30 8 * * *');
    await made('sch-2');
    const shorter = { ...daily, id: 'sch-2', task: 'Shorter.' };
    await lists([daily, shorter]);
    assert.deepEqual(transport.last().action.op, { op: 'cancel', id: 'sch-1' });
    answer(transport, transport.last().request_id, { result: 'schedule', outcome: { result: 'cancelled' } });
    await flush();
    await lists([shorter]);
    assert.equal((await again).ok, true);
    // A post now is a one-off of the daily schedule.
    const writing = adapter.execute({ type: 'feed.generate' });
    const once = transport.last().action.op;
    assert.deepEqual([once.when.every, once.task, once.channel, once.grants], ['once', 'Shorter.', 'feed', [model, page]]);
    await made('sch-3');
    await lists([shorter, { ...shorter, id: 'sch-3', when: once.when }]);
    assert.match((await writing).message, /Writing your post now/);
    assert.equal(adapter.feed.current().writing, true);
    assert.match((await adapter.execute({ type: 'feed.react', id: 'post-1' })).message, /Reactions aren’t kept yet/);
    // A run that only started has what goes on now read, and nothing else; one that ended has the lists read, then the page.
    const sent = transport.sent.length;
    transport.deliver(sampleEvent(1, 1, { kind: 'schedule', outcome: 'fired', schedule_id: 'sch-3' }));
    await flush();
    assert.deepEqual(transport.sent.slice(sent).map(frame => frame.action), [{ action: 'list_schedule_runs' }]);
    transport.deliver(sampleEvent(2, 2, { kind: 'schedule', outcome: 'completed', schedule_id: 'sch-3' }));
    await flush();
    await lists([shorter]);
    answer(transport, last('read_feed').request_id, { result: 'feed', posts: [{ post_id: 'post-2', written_at: '2026-11-04T13:31:00Z', text: 'Wednesday\nOne goal closed.' }, { post_id: 'post-1', written_at: '2026-11-04T13:30:00Z', text: 'Your Tuesday\nTwo goals moved.' }] });
    await flush();
    assert.deepEqual(adapter.getSnapshot().posts.map(post => post.id), ['post-2', 'post-1']);
    assert.deepEqual(adapter.feed.current(), { kind: 'read', schedules: 'read', setup: { prompt: 'Shorter.', time: '08:30', when: 'Every day at 08:30 (UTC)' }, writing: false });
});
test('the Ideas page: the agent\'s suggestions, started, set aside and brought back by id, and read again when a run ends', async () => {
    const { transport, adapter } = connected();
    const last = action => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === action).at(-1);
    const suggestion = (state = 'suggested') => ({ suggestion_id: 'idea-1', title: 'A run plan', summary: 'A week of short runs.', why: 'You set a goal to run 5k.', area: 'health', suggested_at: '2026-11-04T13:30:00Z', state });
    const page = async (suggestions) => {
        answer(transport, last('manage_suggestions').request_id, { result: 'suggestions', outcome: { result: 'listed', suggestions } });
        await flush();
    };
    await page([suggestion()]);
    assert.deepEqual(adapter.getSnapshot().ideas.map(idea => [idea.id, idea.title, idea.domain, idea.state]), [['idea-1', 'A run plan', 'Health & fitness', 'suggested']]);
    assert.deepEqual(adapter.ideas.current(), { kind: 'read', suggesting: false });
    for (const [type, op, state] of [['idea.activate', 'start', 'started'], ['idea.dismiss', 'dismiss', 'dismissed'], ['idea.restore', 'restore', 'suggested']]) {
        const acting = adapter.execute({ type, id: 'idea-1' });
        assert.deepEqual(transport.last().action, { action: 'manage_suggestions', op: { op, id: 'idea-1' } });
        answer(transport, transport.last().request_id, { result: 'suggestions', outcome: { result: 'changed', suggestion: suggestion(state) } });
        await flush();
        await page([suggestion(state)]);
        assert.equal((await acting).ok, true, type);
    }
    const sent = transport.sent.length;
    assert.match((await adapter.execute({ type: 'idea.edit', id: 'idea-1', summary: 'x' })).message, /Start it, and change what it says/);
    assert.equal(transport.sent.length, sent, 'an idea is never rewritten as the owner\'s');
    transport.deliver(sampleEvent(1, 1, { kind: 'schedule', outcome: 'completed', schedule_id: 'sch-1' }));
    await flush();
    answer(transport, transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'manage_schedule' && frame.action.op.op === 'list').at(-1).request_id, { result: 'schedule', outcome: { result: 'listed', schedules: [] } });
    await flush();
    answer(transport, transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'manage_schedule' && frame.action.op.op === 'list-parked').at(-1).request_id, { result: 'schedule', outcome: { result: 'parked', parked: [] } });
    await flush();
    answer(transport, transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'manage_schedule' && frame.action.op.op === 'list-held-hooks').at(-1).request_id, { result: 'schedule', outcome: { result: 'held-hooks', hooks: [] } });
    await flush();
    await page([]);
    assert.deepEqual(adapter.getSnapshot().ideas, []);
    // A chat's run that suggested an idea: the page is read again, with no schedule's notice.
    const reads = () => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'manage_suggestions' && frame.action.op.op === 'list').length;
    const before = reads();
    const ran = (seq, tools) => sampleEvent(seq, seq, { kind: 'activity', state: 'success', event: { event: 'run_summary', event_id: `chat-${seq}:summary`, run_id: `chat-${seq}`, ts: sampleTime(seq), cell_id: `run-${seq}`, chat: true, tools, model_calls: 3, model_calls_refused: 0, peak_input_tokens: 5000, output_tokens: 40, context_window: 65536 } });
    transport.deliver(ran(2, [{ tool: 'room', done: 2, asked: 0, refused: 0, failed: 0 }]));
    await flush();
    assert.equal(reads(), before, 'a run that suggested nothing reads nothing');
    transport.deliver(ran(3, [{ tool: 'idea_suggest', done: 1, asked: 0, refused: 0, failed: 0 }]));
    await flush();
    assert.equal(reads(), before + 1);
    await page([suggestion()]);
    assert.deepEqual(adapter.getSnapshot().ideas.map(idea => idea.id), ['idea-1']);
});
test('a closed connection\'s late callbacks are ignored', () => {
    const transport = new FakeTransport();
    const adapter = new LiveAdapter(transport);
    const old = transport.current;
    old.closed('first try failed');
    adapter.chatSession.reconnect();
    old.opened();
    old.received(JSON.stringify(SAMPLE_WELCOME));
    old.closed('again');
    assert.equal(transport.sent.length, 0);
    assert.equal(adapter.chatSession.getSnapshot().connection.kind, 'reconnecting');
});
/** A transport whose close ends its connection, as the browser's does. */
class ClosingTransport extends FakeTransport {
    close() {
        super.close();
        this.current?.closed('The connection to Hatchling ended.');
    }
}
/** A client on `transport`, and every connection state its listeners heard. */
const watched = transport => {
    const client = new LiveClient(transport, 'raw', () => undefined);
    const heard = [];
    client.subscribe(() => heard.push(client.connection().kind));
    return { client, heard };
};
test('a greeting Hatchling doesn\'t answer is closed and tried again within seconds, saying which step didn\'t come (#844)', () => {
    const transport = new ClosingTransport();
    const { client, heard } = watched(transport);
    client.connect();
    assert.deepEqual(transport.waits.map(wait => wait.ms), [GREETING_MS]);
    assert.ok(GREETING_MS > 10000 && GREETING_MS <= 30000, 'seconds, and longer than the broker waits for the app\'s hello');
    transport.open();
    assert.equal(transport.last().type, 'hello');
    transport.elapse();
    assert.equal(transport.closes, 1, 'the one waiting is closed');
    assert.equal(transport.connects, 2, 'and tried again');
    assert.deepEqual(client.connection(), { kind: 'reconnecting', detail: 'Hatchling didn’t answer the app, so it’s trying again.' });
    transport.elapse();
    assert.equal(transport.connects, 3);
    assert.deepEqual(client.connection(), { kind: 'reconnecting', detail: 'The connection to Hatchling didn’t open, so the app is trying again.' });
    assert.ok(!heard.includes('offline'), `a try again is never shown as offline: ${heard.join(', ')}`);
    transport.open();
    transport.deliver(SAMPLE_WELCOME);
    assert.equal(client.connection().kind, 'ready');
    transport.elapse();
    assert.equal(transport.connects, 3, 'a welcomed connection is kept');
    assert.equal(transport.closes, 2);
});
test('a greeting that ends before its bound waits for the owner, and says why', () => {
    const transport = new FakeTransport();
    const { client } = watched(transport);
    client.connect();
    transport.drop('Nothing listens there.');
    transport.elapse();
    assert.equal(transport.connects, 1);
    assert.deepEqual(client.connection(), { kind: 'offline', detail: 'Nothing listens there.' });
});
test('the owner can always try again: a greeting still waiting is closed and started afresh (#844)', () => {
    const transport = new ClosingTransport();
    const { client, heard } = watched(transport);
    client.connect();
    transport.open();
    client.connect();
    assert.equal(transport.closes, 1, 'the one waiting is closed');
    assert.equal(transport.connects, 2);
    assert.deepEqual(client.connection(), { kind: 'reconnecting', detail: 'Connecting to Hatchling…' });
    assert.equal(transport.waits.filter(wait => wait.live).length, 1, 'one bound, the new try\'s');
    assert.ok(!heard.includes('offline'), `never shown as offline: ${heard.join(', ')}`);
    transport.open();
    transport.deliver(SAMPLE_WELCOME);
    client.connect();
    assert.equal(transport.connects, 2, 'an open connection is kept');
    client.dispose();
    client.connect();
    assert.equal(transport.connects, 2, 'and one closed for good stays closed');
    const unused = new ClosingTransport();
    const never = watched(unused).client;
    never.dispose();
    never.connect();
    assert.equal(unused.connects, 0, 'closed before it ever connected: it never does');
});
test('a connection that ends before the welcome says how to get back in', async () => {
    const transport = new FakeTransport();
    const adapter = new LiveAdapter(transport, 'test-ui');
    transport.drop('Nothing listens there.');
    assert.deepEqual(adapter.chatSession.getSnapshot().connection, { kind: 'offline', detail: 'Nothing listens there.' }, 'never opened: the transport says why');
    await adapter.chatSession.reconnect();
    transport.open();
    transport.drop('The connection to Hatchling ended.');
    const { kind, detail } = adapter.chatSession.getSnapshot().connection;
    assert.equal(kind, 'offline');
    assert.match(detail, /hatchling-host url/, 'opened, then ended before the welcome: a key it took no longer');
    await adapter.chatSession.reconnect();
    transport.open();
    transport.deliver(SAMPLE_WELCOME);
    transport.drop('Wi-Fi dropped.');
    assert.deepEqual(adapter.chatSession.getSnapshot().connection, { kind: 'reconnecting', detail: 'Wi-Fi dropped. The app is trying again.' }, 'after the welcome: the transport says why, and it is tried again');
});
const STILL_AWAY = 'The connection to Hatchling didn’t open. The app keeps trying. If Hatchling isn’t running, open it from the Start menu, or on Linux start it: `sudo systemctl start hatchling`.';
/** The try again that waits comes due: how long it waited, or null when none does. */
const triedAgain = transport => {
    const due = transport.waits.filter(({ live, ms }) => live && ![GREETING_MS, LATE_MS, STOOD_MS].includes(ms));
    assert.ok(due.length <= 1, 'one try again waits at most');
    if (due.length === 0)
        return null;
    due[0].live = false;
    due[0].run();
    return due[0].ms;
};
/** The connection has stood for as long as it takes for the pauses to begin anew. */
const hasStood = transport => {
    const [one, ...more] = transport.waits.filter(({ live, ms }) => live && ms === STOOD_MS);
    assert.equal(more.length, 0);
    one.live = false;
    one.run();
};
/** A client that was welcomed, with all that was kept in. */
const welcomed = (locked = () => Promise.resolve(false)) => {
    const transport = new FakeTransport();
    const client = new LiveClient(transport, 'raw', () => undefined, undefined, locked);
    client.connect();
    transport.open();
    transport.deliver(SAMPLE_WELCOME);
    assert.equal(client.caughtUp(), true);
    return { transport, client };
};
test('a connection that ends after its welcome is tried again by itself, for as long as none opens (#1497)', () => {
    const { transport, client } = welcomed();
    transport.drop('Wi-Fi dropped.');
    assert.deepEqual(client.connection(), { kind: 'reconnecting', detail: 'Wi-Fi dropped. The app is trying again.' });
    assert.equal(transport.connects, 1, 'not at once');
    const waited = [];
    for (let i = 0; i < PAUSES_MS.length + 3; i++) {
        waited.push(triedAgain(transport));
        assert.equal(transport.connects, i + 2);
        transport.drop('Nothing listens there.');
        assert.deepEqual(client.connection(), { kind: 'offline', detail: STILL_AWAY });
    }
    assert.deepEqual(waited, [...PAUSES_MS, ...Array(3).fill(PAUSES_MS.at(-1))], 'by pauses that grow, and then by the longest');
    assert.deepEqual([...PAUSES_MS].sort((a, b) => a - b), [...PAUSES_MS]);
    triedAgain(transport);
    transport.open();
    transport.deliver(SAMPLE_WELCOME);
    assert.equal(client.connection().kind, 'ready', 'and is back without the owner');
    assert.equal(triedAgain(transport), null, 'nothing more is tried');
});
test('a page whose key no longer works says how to get back by itself, and isn’t tried for good (#1497)', () => {
    const { transport, client } = welcomed();
    const seen = [];
    client.subscribe(() => seen.push(client.connection()));
    transport.drop('The connection to Hatchling ended.');
    seen.length = 0;
    let tries = 0;
    for (; tries < 50 && triedAgain(transport) !== null; tries++) {
        transport.open();
        transport.drop('The connection to Hatchling ended.');
        assert.equal(client.connection().kind, 'offline');
        assert.match(client.connection().detail, /open Hatchling from the Start menu/u);
    }
    assert.equal(tries, PAUSES_MS.length);
    assert.equal(seen.length, 1, 'once it’s said it stays: the same isn’t drawn, or read aloud, at each try');
    // Asked by the owner it’s from the start again: Hatchling may only just be coming up.
    client.connect();
    transport.open();
    transport.drop('The connection to Hatchling ended.');
    assert.equal(triedAgain(transport), PAUSES_MS[0]);
});
test('the owner’s own try begins the pauses anew, and takes the place of the one that waits (#1497)', () => {
    const { transport, client } = welcomed();
    transport.drop();
    triedAgain(transport);
    transport.drop();
    triedAgain(transport);
    transport.drop();
    client.connect();
    assert.equal(transport.connects, 4);
    assert.equal(triedAgain(transport), null, 'the one that waited is let go');
    assert.deepEqual(client.connection(), { kind: 'reconnecting', detail: 'Connecting to Hatchling…' });
    transport.drop();
    assert.equal(triedAgain(transport), PAUSES_MS[0]);
});
test('a connection that ends right after each welcome is tried at pauses that grow too, until one stands (#1497)', () => {
    // Whether something was missed, or nothing.
    for (const welcome of [SAMPLE_WELCOME, { ...SAMPLE_WELCOME, kept_to: 999 }]) {
        const { transport, client } = welcomed();
        transport.drop();
        const waited = [];
        for (let i = 0; i < PAUSES_MS.length + 2; i++) {
            waited.push(triedAgain(transport));
            transport.open();
            transport.deliver(welcome);
            assert.equal(client.connection().kind, 'ready');
            transport.drop();
        }
        assert.deepEqual(waited, [...PAUSES_MS, PAUSES_MS.at(-1), PAUSES_MS.at(-1)]);
        triedAgain(transport);
        transport.open();
        transport.deliver(welcome);
        hasStood(transport);
        transport.drop();
        assert.equal(triedAgain(transport), PAUSES_MS[0], 'one that stood a while: from the start');
        assert.equal(transport.waits.filter(({ live, ms }) => live && ms === STOOD_MS).length, 0, 'one that’s gone doesn’t count as standing');
    }
});
test('while Hatchling is away the same is said once, and being turned away after that is tried as often as ever (#1497)', () => {
    const { transport, client } = welcomed();
    const seen = [];
    client.subscribe(() => seen.push(client.connection().detail));
    transport.drop('Gone.');
    for (let i = 0; i < 9; i++) {
        triedAgain(transport);
        transport.drop();
    }
    assert.deepEqual(seen, ['Gone. The app is trying again.', STILL_AWAY]);
    let tries = 0;
    for (; tries < 50 && triedAgain(transport) !== null; tries++) {
        transport.open();
        transport.drop();
    }
    assert.equal(tries, PAUSES_MS.length, 'Hatchling is there again, and may still be starting');
    assert.equal(seen.length, 3);
});
test('a try that comes by itself keeps its bound, gives way to the owner’s own, and hears no late word of the one before (#1497)', async () => {
    const late = [];
    const { transport, client } = welcomed(() => new Promise(done => { late.push(done); }));
    transport.drop();
    triedAgain(transport);
    const [bound] = transport.waits.filter(({ live, ms }) => live && ms === GREETING_MS);
    bound.live = false;
    bound.run();
    assert.deepEqual([transport.connects, client.connection().detail], [3, 'The connection to Hatchling didn’t open, so the app is trying again.']);
    client.connect();
    assert.deepEqual([transport.connects, client.connection().detail], [4, 'Connecting to Hatchling…']);
    assert.equal(triedAgain(transport), null, 'one at a time');
    late[0](true);
    await flush();
    assert.equal(client.connection().kind, 'reconnecting', 'that it was locked was said of a connection that’s over');
});
test('a locked Hatchling, a message the app can’t read and an app that’s closed aren’t tried again (#1497)', async () => {
    const locked = welcomed(() => Promise.resolve(true));
    locked.transport.drop();
    await flush();
    assert.equal(locked.client.connection().kind, 'locked');
    assert.equal(triedAgain(locked.transport), null);
    const unread = welcomed();
    unread.transport.deliver('not a frame');
    assert.equal(unread.client.connection().kind, 'unavailable');
    assert.equal(triedAgain(unread.transport), null);
    const closed = welcomed();
    closed.transport.drop();
    closed.client.dispose();
    assert.equal(triedAgain(closed.transport), null);
    assert.equal(closed.transport.connects, 1);
});
test('the file with what the owner has said names the side chat each message was said in (WO-081)', async (context) => {
    const { transport, adapter } = connected();
    const last = action => transport.sent.findLast(frame => frame.action?.action === action);
    await flush();
    answer(transport, last('manage_chats').request_id, { result: 'chats', outcome: { result: 'listed', chats: [{ chat_id: 'side-1', title: 'Taxes', opened_at: 1790000000, memory: 'shared' }] } });
    await flush();
    const real = { document: globalThis.document, create: URL.createObjectURL }, link = { setAttribute() { }, click() { }, remove() { } };
    let blob = null;
    globalThis.document = { createElement: () => link, body: { append() { } } };
    URL.createObjectURL = made => { blob = made; return 'blob:test-1'; };
    // The file's address is let go a minute later: nothing waits for that here.
    context.mock.timers.enable({ apis: ['setTimeout'] });
    try {
        const given = adapter.whatYouSaid.download();
        await flush();
        const said = (id, chat) => ({ id: `said/${id}`, at: 1793707200, chat_id: chat, text: `m${id}` });
        answer(transport, last('manage_said').request_id, { result: 'said', outcome: { result: 'listed', on: true, count: 2, messages: [said(2, 'side-1'), said(1, 'local')] } });
        assert.equal((await given).ok, true);
        assert.match(await blob.text(), /in “Taxes”\n\nm2\n\n---- [^\n]+in the main chat\n\nm1\n$/u);
    }
    finally {
        URL.createObjectURL = real.create;
        globalThis.document = real.document;
    }
});
test('chat: typed events become messages; replays replace, never duplicate; a side chat is there once it\'s listed', async () => {
    const { transport, adapter } = connected();
    replay(transport);
    const first = adapter.getSnapshot();
    const { chats, messages } = first;
    assert.deepEqual(chats, [{ id: 'main', title: 'Main', channelId: null, pinned: false, archived: false, unread: false, updatedAt: sampleTime(13) }]);
    assert.deepEqual(messages.slice(0, 2).map(item => [item.id, item.role, item.kind, item.text, item.time]), [['message-1', 'user', 'text', 'Please check the sample release notes.', '09:00'], ['message-2', 'agent', 'text', 'On it. I will ask four helpers.', '09:00']]);
    transport.deliver(sampleEvent(17, 20, { kind: 'chat_message', chat_id: 'main', message_id: 'message-2', author: 'agent', text: 'On it. Four helpers are working.' }));
    transport.deliver(sampleEvent(18, 21, { kind: 'chat_message', chat_id: 'side-1', message_id: 'message-9', author: 'system', text: 'A [notice](https://example.invalid) as plain text.' }));
    assert.deepEqual([adapter.getSnapshot().messages.length, adapter.getSnapshot().chats.length], [3, 1], 'not shown before the list has its chat');
    answer(transport, transport.sent.find(frame => frame.action?.action === 'manage_chats').request_id, { result: 'chats', outcome: { result: 'listed', chats: [{ chat_id: 'side-1', title: 'Taxes', opened_at: 1790000000, memory: 'shared' }] } });
    await flush();
    const after = adapter.getSnapshot();
    assert.equal(after.messages.length, 4);
    assert.equal(after.messages[1].text, 'On it. Four helpers are working.');
    assert.deepEqual(after.messages[3], { id: 'message-9', chatId: 'side-1', time: '09:00', source: null, reaction: null, kind: 'notice', role: 'agent', text: 'A [notice](https://example.invalid) as plain text.', evidenceId: null });
    assert.deepEqual(after.chats.map(item => [item.id, item.title, item.updatedAt]), [['main', 'Main', sampleTime(20)], ['side-1', 'Taxes', sampleTime(21)]]);
    assert.notEqual(after.messages[0], first.messages[0], 'a new snapshot, not a mutated one');
    assert.deepEqual(after.messages[0], first.messages[0]);
    assert.equal(first.messages[1].text, 'On it. I will ask four helpers.', 'an earlier snapshot keeps what it said');
    assert.deepEqual(new LiveAdapter(new FakeTransport()).getSnapshot().chats.map(item => [item.id, 'updatedAt' in item]), [['main', false]]);
});
test('an answered idea is found in the chat by the run the broker names, or in Activity, or nowhere', async () => {
    const { transport, adapter } = connected();
    const last = action => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === action).at(-1);
    const card = (id, answered) => ({ suggestion_id: id, title: id, summary: 's', why: 'w', area: 'health', suggested_at: '2026-11-04T13:30:00Z', state: 'answered', run: 'run-z', ...(answered === undefined ? {} : { answered_in: answered }) });
    const summary = (seq, cell) => sampleEvent(seq, seq, { kind: 'activity', state: 'success', event: { event: 'run_summary', event_id: `chat-${seq}:summary`, run_id: `chat-${seq}`, ts: sampleTime(seq), cell_id: cell, chat: true, tools: [], model_calls: 1, model_calls_refused: 0, peak_input_tokens: 1, output_tokens: 1 } });
    replay(transport, [
        sampleEvent(1, 1, { kind: 'chat_message', chat_id: 'local', message_id: 'm-1', author: 'agent', text: 'Suggested one.', run: 'run-z' }),
        sampleEvent(2, 2, { kind: 'chat_message', chat_id: 'local', message_id: 'm-2', author: 'agent', text: 'Working on it.', run: 'run-a' }),
        sampleEvent(3, 3, { kind: 'chat_message', chat_id: 'local', message_id: 'm-3', author: 'agent', text: 'The plan.', run: 'run-a' }),
        summary(4, 'run-a'),
        summary(5, 'run-b'),
    ]);
    answer(transport, last('manage_suggestions').request_id, { result: 'suggestions', outcome: { result: 'listed', suggestions: [
                card('here', { run: 'run-a', chat_id: 'local' }),
                card('elsewhere', { run: 'run-a', chat_id: 'side-1' }),
                card('cleared', { run: 'run-b', chat_id: 'local' }),
                card('gone', { run: 'run-c', chat_id: 'local' }),
                card('before this was kept'),
                card('none', null),
            ] } });
    await flush();
    assert.deepEqual(adapter.ideas.answer('here'), { message: { id: 'm-3', chatId: 'main' }, record: 'chat-4:summary', loading: false }, 'the last that run said');
    assert.deepEqual(adapter.ideas.answer('elsewhere'), { message: null, record: 'chat-4:summary', loading: false });
    assert.deepEqual(adapter.ideas.answer('cleared'), { message: null, record: 'chat-5:summary', loading: false });
    assert.deepEqual(adapter.ideas.answer('gone'), { message: null, record: null, loading: false });
    for (const id of ['before this was kept', 'none', 'no such idea'])
        assert.equal(adapter.ideas.answer(id), null, id);
    // Its record is one Activity shows.
    assert.ok(adapter.getSnapshot().threads.some(thread => thread.id === 'chat-5:summary'));
});
test('before its first welcome the app doesn’t say it has what was kept for it', () => {
    const transport = new FakeTransport();
    const client = new LiveClient(transport, 'test-ui', () => undefined);
    assert.equal(client.hasKept(), false);
    client.connect();
    transport.open();
    assert.equal(client.hasKept(), false);
    transport.deliver(SAMPLE_WELCOME);
    assert.equal(client.hasKept(), true, 'nothing was');
});
test('until the app has all that was kept for it as it connected, an answer may still be on its way', async () => {
    const transport = new FakeTransport();
    const adapter = new LiveAdapter(transport, 'test-ui');
    const card = { suggestion_id: 'one', title: 'one', summary: 's', why: 'w', area: 'health', suggested_at: '2026-11-04T13:30:00Z', state: 'answered', answered_in: { run: 'run-a', chat_id: 'local' } };
    const said = (seq, run) => sampleEvent(seq, seq, { kind: 'chat_message', chat_id: 'local', message_id: `m-${seq}`, author: 'agent', text: 'A word.', run });
    transport.open();
    transport.deliver({ ...SAMPLE_WELCOME, kept_to: 7 });
    const listed = transport.sent.filter(frame => frame.action?.action === 'manage_suggestions').at(-1).request_id;
    answer(transport, listed, { result: 'suggestions', outcome: { result: 'listed', suggestions: [card] } });
    await flush();
    const loading = () => adapter.ideas.answer('one').loading;
    assert.equal(loading(), true, 'nothing of it has come');
    replay(transport, [said(2, 'run-0'), said(6, 'run-1')]);
    assert.equal(loading(), true, 'one of it is still to come');
    replay(transport, [said(7, 'run-a')]);
    assert.deepEqual(adapter.ideas.answer('one'), { message: { id: 'm-7', chatId: 'main' }, record: null, loading: false });
    // What comes from then on doesn't make it wait again.
    replay(transport, [said(9, 'run-b')]);
    assert.equal(loading(), false);
});
test('welcomed again, the app asks for what it hasn’t had, and for everything kept when its place means nothing any more', async () => {
    const { transport, adapter } = connected();
    const card = { suggestion_id: 'one', title: 'one', summary: 's', why: 'w', area: 'health', suggested_at: '2026-11-04T13:30:00Z', state: 'answered', answered_in: { run: 'run-a', chat_id: 'local' } };
    const said = (seq, id, run) => sampleEvent(seq, seq, { kind: 'chat_message', chat_id: 'local', message_id: id, author: 'agent', text: 'A word.', run });
    const again = async (kept_to) => {
        transport.drop();
        await adapter.chatSession.reconnect();
        transport.open();
        transport.deliver({ ...SAMPLE_WELCOME, ...kept_to === undefined ? {} : { kept_to } });
        const listed = transport.sent.filter(frame => frame.action?.action === 'manage_suggestions').at(-1).request_id;
        answer(transport, listed, { result: 'suggestions', outcome: { result: 'listed', suggestions: [card] } });
        await flush();
        return transport.sent.filter(frame => frame.type === 'subscribe').at(-1).after_seq;
    };
    const loading = () => adapter.ideas.answer('one').loading;
    const shown = () => adapter.getSnapshot().messages.map(message => message.id);
    replay(transport, [said(5, 'm-1'), said(7, 'm-2')]);
    // More came while the app was away: it waits for that.
    assert.equal(await again(9), 7);
    assert.equal(loading(), true, 'what came meanwhile isn’t here yet');
    replay(transport, [said(9, 'm-3', 'run-a')]);
    assert.equal(loading(), false);
    // Nothing came: it has it all.
    assert.equal(await again(9), 9);
    assert.equal(loading(), false);
    // The numbers began anew: what’s kept is asked for from the start, and a message it has isn’t shown twice.
    assert.equal(await again(4), null);
    assert.equal(loading(), true);
    replay(transport, [said(2, 'm-3', 'run-a'), said(4, 'm-4')]);
    assert.equal(loading(), false);
    assert.deepEqual(shown(), ['m-1', 'm-2', 'm-3', 'm-4']);
    // Nothing is kept: there’s nothing to wait for, and whatever comes next is taken.
    assert.equal(await again(), null);
    assert.equal(loading(), false);
    replay(transport, [said(1, 'm-5')]);
    assert.equal(shown().at(-1), 'm-5');
});
test('an answer that came in parts is shown whole, and what isn’t its own is passed over', async () => {
    const transport = new FakeTransport();
    const adapter = new LiveAdapter(transport, 'test-ui');
    transport.open();
    transport.deliver(SAMPLE_WELCOME);
    const asked = () => transport.sent.filter(frame => frame.action?.action === 'read_feed').at(-1).request_id;
    const posts = (...ids) => ({ result: 'feed', posts: ids.map(id => ({ post_id: id, written_at: '2026-12-01T08:00:00Z', text: `${id}\nWords.` })) });
    const part = (request_id, result) => transport.deliver({ type: 'action_part', request_id, result });
    const feed = () => JSON.stringify(adapter.getSnapshot().posts);
    part(asked(), posts('p-1', 'p-2'));
    part('another', posts('p-x'));
    part(asked(), posts('p-3'));
    await flush();
    assert.doesNotMatch(feed(), /p-1/, 'not before all of it is here');
    answer(transport, asked(), posts('p-4'));
    await flush();
    assert.deepEqual([...new Set(feed().match(/p-[\dx]/gu))], ['p-1', 'p-2', 'p-3', 'p-4']);
    // Cut off partway, the parts go with the connection.
    transport.drop();
    await adapter.chatSession.reconnect();
    transport.open();
    transport.deliver(SAMPLE_WELCOME);
    part(asked(), posts('p-5'));
    answer(transport, asked(), { result: 'refused', reason: 'too_big' });
    await flush();
    assert.equal(adapter.chatSession.getSnapshot().connection.kind, 'ready');
    assert.doesNotMatch(feed(), /p-5/);
});
test('an answer that ran out of steps offers to keep what was asked; the owner\'s press keeps it as their own card', async () => {
    const { transport, adapter } = connected();
    const last = action => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === action).at(-1);
    const keeps = () => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'manage_suggestions' && frame.action.op.op === 'keep').length;
    replay(transport, [
        sampleEvent(1, 1, { kind: 'chat_message', chat_id: 'local', message_id: 'm-1', author: 'user', text: 'Make the tools.' }),
        sampleEvent(2, 2, { kind: 'chat_message', chat_id: 'local', message_id: 'm-2', author: 'agent', text: 'This far.', run: 'run-a', out_of_steps: true }),
        sampleEvent(3, 3, { kind: 'chat_message', chat_id: 'local', message_id: 'm-3', author: 'agent', text: 'Done.', run: 'run-b' }),
        sampleEvent(5, 5, { kind: 'chat_message', chat_id: 'local', message_id: 'm-5', author: 'agent', text: 'No run named.', out_of_steps: true }),
        // The record of the one that said it's done: it answered the owner.
        sampleEvent(6, 6, { kind: 'activity', state: 'success', event: { event: 'run_summary', event_id: 'run-b:summary', run_id: 'run-b', cell_id: 'run-b', ts: sampleTime(6), chat: true, tools: [], model_calls: 1, model_calls_refused: 0, peak_input_tokens: 10, output_tokens: 5 } }),
    ]);
    const messages = () => adapter.getSnapshot().messages;
    assert.deepEqual(messages().map(item => item.id), ['m-1', 'm-2', 'm-2:keep', 'm-3', 'm-3:trail', 'm-5'], 'only an answer that names its run');
    const offer = messages()[2];
    assert.deepEqual(offer, { ...offer, id: 'm-2:keep', chatId: 'main', source: null, reaction: null, kind: 'choice', role: 'agent', text: 'The agent stopped before it finished. Keep what you asked for later, on your Ideas page?', options: ['Keep for later'], selected: null });
    // Any other choice, or an offer that isn't one, keeps nothing and asks the broker nothing.
    for (const [id, option] of [['m-2:keep', 'Something else'], ['m-3:keep', 'Keep for later'], ['m-2', 'Keep for later']])
        assert.match((await adapter.execute({ type: 'message.choose', id, option })).message, /cannot do this from the app yet/, id);
    assert.equal(keeps(), 0);
    // The broker no longer offers it: nothing is marked kept.
    let choosing = adapter.execute({ type: 'message.choose', id: 'm-2:keep', option: 'Keep for later' });
    await flush();
    assert.deepEqual(transport.last().action, { action: 'manage_suggestions', op: { op: 'keep', run: 'run-a' } });
    answer(transport, transport.last().request_id, { result: 'suggestions', outcome: { result: 'not_found' } });
    assert.match((await choosing).message, /can’t be kept now/);
    assert.equal(messages()[2].selected, null);
    // It keeps it: the page is read again, and the offer shows the choice made.
    choosing = adapter.execute({ type: 'message.choose', id: 'm-2:keep', option: 'Keep for later' });
    await flush();
    const card = { suggestion_id: 'idea-k', title: 'Pick up where a chat stopped', summary: 'Make the tools.', why: 'You kept it for later.', area: 'productivity', suggested_at: '2026-11-04T13:30:00Z', state: 'suggested', source: { kind: 'chat' }, run: 'run-a' };
    answer(transport, transport.last().request_id, { result: 'suggestions', outcome: { result: 'changed', suggestion: card } });
    await flush();
    answer(transport, last('manage_suggestions').request_id, { result: 'suggestions', outcome: { result: 'listed', suggestions: [card] } });
    assert.deepEqual(await choosing, { ok: true, message: 'Kept on your Ideas page. Start it from there when you’re ready.' });
    assert.equal(keeps(), 2);
    assert.equal(messages()[2].selected, 'Keep for later');
    assert.deepEqual(adapter.getSnapshot().ideas.map(idea => [idea.id, idea.title]), [['idea-k', 'Pick up where a chat stopped']]);
});
test('the last answer, when it ran out of steps, offers to keep going first; one press sends one message', async () => {
    const { transport, adapter } = connected();
    const goings = () => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'keep_going');
    const said = (seq, id, author, extra = {}) => sampleEvent(seq, seq, { kind: 'chat_message', chat_id: 'local', message_id: id, author, text: id, ...extra });
    const offers = () => adapter.getSnapshot().messages.filter(item => item.kind === 'choice').map(item => [item.id, item.options, item.selected]);
    const press = (id, option = 'Keep going') => adapter.execute({ type: 'message.choose', id, option });
    const reply = result => answer(transport, goings().at(-1).request_id, result);
    const stopped = { run: 'run-a', out_of_steps: true };
    replay(transport, [
        said(1, 'm-1', 'user'),
        said(2, 'm-2', 'agent', stopped),
        // Hatchling's own word after it doesn't end the offer.
        said(3, 'm-3', 'system'),
        // Nor does what a schedule says there, once its run's record says that it was one.
        said(4, 'm-3b', 'agent', { run: 'run-s' }),
        sampleEvent(5, 5, { kind: 'activity', state: 'success', event: { event: 'run_summary', event_id: 's-1:summary', run_id: 's-1', cell_id: 'run-s', ts: sampleTime(5), chat: false, tools: [], model_calls: 1, model_calls_refused: 0, peak_input_tokens: 10, output_tokens: 5 } }),
    ]);
    assert.deepEqual(offers(), [['m-2:going', ['Keep going'], null], ['m-2:keep', ['Keep for later'], null]], 'keep going comes first');
    assert.deepEqual(adapter.getSnapshot().messages.filter(item => item.kind === 'choice').map(item => item.text), [
        'The agent stopped before it finished. Have it carry on from where it stopped?',
        'Or keep what you asked for later, on your Ideas page?',
    ]);
    // What isn't the offer asks nothing.
    for (const [id, option] of [['m-2:going', 'Something else'], ['m-1:going', 'Keep going'], ['m-3:going', 'Keep going'], ['m-2', 'Keep going'], ['m-2:keep', 'Keep going']])
        assert.match((await press(id, option)).message, /cannot do this from the app yet/, id);
    assert.equal(goings().length, 0);
    // Not taken, for each reason: it's said, and the offer stands.
    for (const [reason, words] of [['not_connected', /not connected/], ['bad_request', /no such conversation/], ['unavailable', /right now/], ['not_granted', /may not/]]) {
        const pressed = press('m-2:going');
        reply({ result: 'refused', reason });
        const told = await pressed;
        assert.equal(told.ok, false);
        assert.match(told.message, words);
        assert.deepEqual(offers()[0], ['m-2:going', ['Keep going'], null], reason);
    }
    let pressed = press('m-2:going');
    reply({ result: 'run_stopped', chat_id: 'local' });
    assert.match((await pressed).message, /something else/);
    // Pressed twice, it's sent once, and shows the choice made at once.
    const before = goings().length;
    pressed = press('m-2:going');
    assert.deepEqual(offers()[0], ['m-2:going', ['Keep going'], 'Keep going']);
    assert.equal((await press('m-2:going')).ok, false);
    assert.equal(goings().length, before + 1);
    assert.deepEqual(goings().at(-1).action, { action: 'keep_going', chat_id: 'local' });
    reply({ result: 'message_accepted', message_id: 'm-4' });
    assert.deepEqual(await pressed, { ok: true, message: 'Asked the agent to keep going.' });
    // The choice stays shown where it was made; only the new last answer offers it.
    transport.deliver(said(6, 'm-4', 'user'));
    transport.deliver(said(7, 'm-5', 'agent', { run: 'run-b', out_of_steps: true }));
    assert.deepEqual(offers(), [
        ['m-2:going', ['Keep going'], 'Keep going'], ['m-2:keep', ['Keep for later'], null],
        ['m-5:going', ['Keep going'], null], ['m-5:keep', ['Keep for later'], null],
    ]);
    // The owner says something else instead: that answer is past.
    transport.deliver(said(8, 'm-6', 'user'));
    assert.deepEqual(offers().at(-1), ['m-5:keep', ['Keep for later'], null]);
    assert.equal(adapter.getSnapshot().messages.find(item => item.id === 'm-5:keep').text, 'The agent stopped before it finished. Keep what you asked for later, on your Ideas page?');
    assert.match((await press('m-5:going')).message, /cannot do this from the app yet/);
});
test('“Keep going” is under the owner’s own last answer: what a schedule says in between neither takes it nor gets one (#1482)', () => {
    const limit = { out_of_steps: true };
    const theirs = [['m-2:going', ['Keep going']]];
    const stand = () => {
        const { transport, adapter } = connected();
        let seq = 0;
        const tell = body => replay(transport, [sampleEvent(++seq, seq, body)]);
        return {
            said: (id, author, extra = {}) => tell({ kind: 'chat_message', chat_id: 'local', message_id: id, author, text: id, ...extra }),
            record: (run, chat) => tell({ kind: 'activity', state: 'success', event: { event: 'run_summary', event_id: `${run}:summary`, run_id: run, cell_id: run, ts: sampleTime(seq), chat, tools: [], model_calls: 1, model_calls_refused: 0, peak_input_tokens: 10, output_tokens: 5 } }),
            goings: () => adapter.getSnapshot().messages.filter(item => item.kind === 'choice' && item.options.includes('Keep going')).map(item => [item.id, item.options]),
        };
    };
    // Between the owner's answer and now, before its run's record came and after.
    const between = stand();
    between.said('m-1', 'user');
    between.said('m-2', 'agent', { run: 'run-a', ...limit });
    assert.deepEqual(between.goings(), theirs);
    between.record('run-a', true);
    between.said('m-3', 'agent', { run: 'run-s' });
    assert.deepEqual(between.goings(), theirs, 'its record isn’t here yet');
    between.record('run-s', false);
    assert.deepEqual(between.goings(), theirs, 'it answered nobody');
    // Another answer to the owner is the last one.
    between.said('m-4', 'agent', { run: 'run-b' });
    between.record('run-b', true);
    assert.deepEqual(between.goings(), []);
    // One of a schedule gets none for itself, whatever is said of it.
    const itself = stand();
    itself.record('run-s', false);
    itself.said('m-3', 'agent', { run: 'run-s', ...limit });
    assert.deepEqual(itself.goings(), []);
    itself.said('m-1', 'user');
    itself.said('m-2', 'agent', { run: 'run-a', ...limit });
    itself.record('run-t', false);
    itself.said('m-5', 'agent', { run: 'run-t', ...limit });
    assert.deepEqual(itself.goings(), theirs);
});
test('an offer to keep going ends when there is nothing to carry on from, and stays taken when the answer is lost', async () => {
    const started = () => {
        const { transport, adapter } = connected();
        replay(transport, [sampleEvent(1, 1, { kind: 'chat_message', chat_id: 'local', message_id: 'm-1', author: 'agent', text: 'This far.', run: 'run-a', out_of_steps: true })]);
        const going = () => adapter.getSnapshot().messages.find(item => item.id === 'm-1:going');
        return { transport, adapter, going, press: () => adapter.execute({ type: 'message.choose', id: 'm-1:going', option: 'Keep going' }) };
    };
    const asked = started();
    const pressed = asked.press();
    answer(asked.transport, asked.transport.last().request_id, { result: 'nothing_to_continue', chat_id: 'local' });
    assert.deepEqual(await pressed, { ok: false, message: 'There’s nothing to carry on from now. Say what you want next.' });
    assert.equal(asked.going(), undefined);
    const fresh = started();
    const starting = fresh.adapter.conversations.start('main');
    await flush();
    answer(fresh.transport, fresh.transport.sent.filter(frame => frame.action?.action === 'new_conversation').at(-1).request_id, { result: 'conversation_started', chat_id: 'local' });
    await starting;
    assert.equal(fresh.going(), undefined, 'a new conversation carries on from nothing');
    // Started on another device, or before this page was opened: the broker's notice says so, in the words its source has.
    const elsewhere = started();
    const notice = /"(New conversation\. [^"]+)"/.exec(readFileSync('../crates/hatchling-broker/src/api_ops.rs', 'utf8'))[1];
    elsewhere.transport.deliver(sampleEvent(2, 2, { kind: 'chat_message', chat_id: 'local', message_id: 'm-2', author: 'system', text: notice }));
    assert.equal(elsewhere.going(), undefined);
    const lost = started();
    const unanswered = lost.press();
    lost.transport.drop();
    assert.equal((await unanswered).ok, false);
    assert.equal(lost.going().selected, 'Keep going', 'it may have been sent');
    const offline = started();
    offline.transport.drop();
    assert.equal((await offline.press()).ok, false);
    assert.equal(offline.going().selected, null, 'nothing was sent');
});
test('Hatchling\'s notice of a memory it kept automatically offers to forget it, by the id the broker gave; the owner\'s press forgets it', async () => {
    const { transport, adapter } = connected();
    const forgets = () => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'manage_memory' && frame.action.op.op === 'forget');
    const lists = () => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'manage_memory' && frame.action.op.op === 'list');
    replay(transport, [
        sampleEvent(1, 1, { kind: 'chat_message', chat_id: 'local', message_id: 'n-1', author: 'system', text: 'Remembered: “Pepper is a cat.” Kept automatically.', remembered: 'user/kept-1' }),
        sampleEvent(2, 2, { kind: 'chat_message', chat_id: 'local', message_id: 'n-2', author: 'system', text: 'Remembered: “They like tea.” You approved it.' }),
        sampleEvent(3, 3, { kind: 'chat_message', chat_id: 'local', message_id: 'n-3', author: 'agent', text: 'Noted, user/kept-2.', remembered: 'user/kept-2' }),
    ]);
    const messages = () => adapter.getSnapshot().messages;
    assert.deepEqual(messages().map(item => item.id), ['n-1', 'n-1:forget', 'n-2', 'n-3'], 'only the broker\'s notice that names what it kept');
    const offer = messages()[1];
    assert.deepEqual(offer, { ...offer, id: 'n-1:forget', chatId: 'main', source: null, reaction: null, kind: 'choice', role: 'agent', text: 'Not right? Forget it, and the agent isn’t given it from your next message on.', options: ['Forget it'], selected: null });
    // Any other choice, or an offer that isn't one, forgets nothing.
    for (const [id, option] of [['n-1:forget', 'Something else'], ['n-2:forget', 'Forget it'], ['n-3:forget', 'Forget it'], ['n-1', 'Forget it']])
        assert.match((await adapter.execute({ type: 'message.choose', id, option })).message, /cannot do this from the app yet/, id);
    assert.equal(forgets().length, 0);
    // It was gone already: said, and the offer stands.
    let choosing = adapter.execute({ type: 'message.choose', id: 'n-1:forget', option: 'Forget it' });
    await flush();
    assert.deepEqual(transport.last().action, { action: 'manage_memory', op: { op: 'forget', id: 'user/kept-1' } });
    answer(transport, transport.last().request_id, { result: 'memory', outcome: { result: 'not_found' } });
    await flush();
    answer(transport, lists().at(-1).request_id, { result: 'memory', outcome: { result: 'listed', kept: [] } });
    assert.deepEqual(await choosing, { ok: false, message: 'That was no longer kept.' });
    assert.equal(messages()[1].selected, null);
    // Forgotten: the offer shows the choice made.
    choosing = adapter.execute({ type: 'message.choose', id: 'n-1:forget', option: 'Forget it' });
    // Pressed twice, it's asked once, and the second press says no error.
    const pressed = forgets().length;
    assert.deepEqual(await adapter.execute({ type: 'message.choose', id: 'n-1:forget', option: 'Forget it' }), { ok: true, message: '' });
    assert.equal(forgets().length, pressed);
    await flush();
    answer(transport, transport.last().request_id, { result: 'memory', outcome: { result: 'forgotten' } });
    await flush();
    answer(transport, lists().at(-1).request_id, { result: 'memory', outcome: { result: 'listed', kept: [] } });
    assert.deepEqual(await choosing, { ok: true, message: 'Forgotten. The agent isn’t given it any more.' });
    assert.equal(forgets().length, 2);
    assert.equal(messages()[1].selected, 'Forget it');
});
test('the notice of a wish that took an older one’s place offers to bring that one back, while it can be (WO-081)', async () => {
    const { transport, adapter } = connected();
    const ops = op => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'manage_memory' && frame.action.op.op === op);
    const lists = kept => answer(transport, ops('list').at(-1).request_id, { result: 'memory', outcome: { result: 'listed', kept } });
    const newer = { id: 'user/kept-1', content: 'Answer in English.', kept_at: 1797595200, approved: true, from: { from: 'loop' }, replaces: 'Answer in German.' };
    replay(transport, [
        sampleEvent(1, 1, { kind: 'chat_message', chat_id: 'local', message_id: 'n-1', author: 'system', text: 'Remembered: “Answer in English.”', remembered: 'user/kept-1', brings_back: 'user/kept-0' }),
        sampleEvent(2, 2, { kind: 'chat_message', chat_id: 'local', message_id: 'n-2', author: 'agent', text: 'Noted.', brings_back: 'user/kept-0' }),
    ]);
    const offer = () => adapter.getSnapshot().messages.find(item => item.id === 'n-1:back');
    // Not before the list says that it can be brought back.
    assert.equal(offer(), undefined);
    const reading = adapter.memoryDetails.retry();
    await flush();
    lists([{ ...newer, brings_back: 'user/kept-0' }]);
    await flush();
    assert.deepEqual([offer().options, offer().selected], [['Bring the older one back'], null]);
    assert.ok(adapter.getSnapshot().messages.every(item => item.id !== 'n-2:back'), 'only the broker’s notice');
    for (const [id, option] of [['n-1:back', 'Something else'], ['n-2:back', 'Bring the older one back']])
        assert.equal((await adapter.execute({ type: 'message.choose', id, option })).ok, false, id);
    assert.equal(ops('restore').length, 0);
    // One that wasn't brought back isn't shown as if it was, and can be asked for again.
    const failing = adapter.execute({ type: 'message.choose', id: 'n-1:back', option: 'Bring the older one back' });
    await flush();
    answer(transport, ops('restore').at(-1).request_id, { result: 'memory', outcome: { result: 'failed' } });
    assert.deepEqual([(await failing).ok, offer().selected], [false, null]);
    const choosing = adapter.execute({ type: 'message.choose', id: 'n-1:back', option: 'Bring the older one back' });
    await flush();
    assert.deepEqual(ops('restore').at(-1).action.op, { op: 'restore', id: 'user/kept-0' });
    // Pressed twice, it's asked once, and the second press says no error.
    const again = await adapter.execute({ type: 'message.choose', id: 'n-1:back', option: 'Bring the older one back' });
    assert.deepEqual([again, ops('restore').length], [{ ok: true, message: '' }, 2]);
    answer(transport, ops('restore').at(-1).request_id, { result: 'memory', outcome: { result: 'restored' } });
    await flush();
    lists([newer, { ...newer, id: 'user/kept-0', content: 'Answer in German.' }]);
    await flush();
    answer(transport, ops('recently_forgotten').at(-1).request_id, { result: 'memory', outcome: { result: 'recently_forgotten', forgotten: [] } });
    assert.equal((await choosing).ok, true);
    assert.equal(offer().selected, 'Bring the older one back');
    void reading;
});
test('an answer from a run is followed by what the run used, opening its record; until the record comes, the answer stands alone', () => {
    const { transport, adapter } = connected();
    const summary = (seq, cell, chat, tools) => sampleEvent(seq, seq, { kind: 'activity', state: 'success', event: { event: 'run_summary', event_id: `s-${seq}:summary`, run_id: `s-${seq}`, ts: sampleTime(seq), cell_id: cell, chat, tools, model_calls: 2, model_calls_refused: 0, peak_input_tokens: 5000, output_tokens: 40, context_window: 16384 } });
    const goals = { tool: 'goals_read', done: 1, asked: 0, refused: 0, failed: 0 };
    const web = { tool: 'web_page', done: 0, asked: 0, refused: 1, failed: 0 };
    replay(transport, [
        sampleEvent(1, 1, { kind: 'chat_message', chat_id: 'local', message_id: 'm-1', author: 'user', text: 'My goals?' }),
        sampleEvent(2, 2, { kind: 'chat_message', chat_id: 'local', message_id: 'm-2', author: 'agent', text: 'Ship 1.0.', run: 'run-a' }),
        sampleEvent(3, 3, { kind: 'chat_message', chat_id: 'local', message_id: 'm-3', author: 'agent', text: 'No run named.' }),
        sampleEvent(4, 4, { kind: 'chat_message', chat_id: 'local', message_id: 'm-4', author: 'agent', text: 'Hello.', run: 'run-b' }),
        sampleEvent(5, 5, { kind: 'chat_message', chat_id: 'local', message_id: 'm-5', author: 'agent', text: 'A scheduled run’s answer.', run: 'run-c' }),
    ]);
    assert.deepEqual(adapter.getSnapshot().messages.map(item => item.id), ['m-1', 'm-2', 'm-3', 'm-4', 'm-5'], 'no record yet: the answers alone');
    transport.deliver(summary(6, 'run-a', true, [goals, web]));
    transport.deliver(summary(7, 'run-b', true, []));
    transport.deliver(summary(8, 'run-c', false, [goals]));
    const messages = adapter.getSnapshot().messages;
    assert.deepEqual(messages.map(item => item.id), ['m-1', 'm-2', 'm-2:trail', 'm-3', 'm-4', 'm-4:trail', 'm-5', 'm-5:trail'], 'a scheduled run’s answer has its line too');
    assert.deepEqual(messages[2], { id: 'm-2:trail', chatId: 'main', time: '09:00', source: null, reaction: null, kind: 'notice', role: 'agent', text: 'Used: Read your goals · Read a web page (1 refused)', evidenceId: 's-6:summary' });
    assert.equal(messages[5].text, 'Used no tools: this answer came from the model alone.');
    // #876: a run that turned its model's thinking off says so on its answer's line.
    const off = (seq, cell, tools, thinking_off) => sampleEvent(seq, seq, { kind: 'activity', state: 'success', event: { event: 'run_summary', event_id: `s-${seq}:summary`, run_id: `s-${seq}`, ts: sampleTime(seq), cell_id: cell, chat: true, tools, model_calls: 3, model_calls_refused: 0, peak_input_tokens: 5000, output_tokens: 40, context_window: 16384, thinking_off } });
    transport.deliver(off(9, 'run-a', [goals], 1));
    transport.deliver(off(10, 'run-b', [], 2));
    const later = adapter.getSnapshot().messages;
    assert.equal(later[2].text, 'Used: Read your goals · Written with thinking off');
    assert.equal(later[5].text, 'Used no tools: this answer came from the model alone. Written with thinking off.');
    transport.deliver(off(11, 'run-a', [goals], 0));
    assert.equal(adapter.getSnapshot().messages[2].text, 'Used: Read your goals', 'none turned off, nothing said');
    // WO-053: what the run did outside itself, from the broker's record: the answer may claim 30 files, the line says 29.
    const did = (seq, counts) => sampleEvent(seq, seq, { kind: 'activity', state: 'success', event: { event: 'run_summary', event_id: `s-${seq}:summary`, run_id: `s-${seq}`, ts: sampleTime(seq), cell_id: 'run-a', chat: true, tools: [goals], model_calls: 3, model_calls_refused: 0, peak_input_tokens: 5000, output_tokens: 40, context_window: 16384, did: { files: 0, commands: 0, commands_failed: 0, handed_over: 0, ...counts } } });
    const cases = [
        [{ files: 29, commands: 2, commands_failed: 1, handed_over: 1 }, 'Did: wrote 29 files and ran 2 commands (1 failed) in its computer · gave you 1 item. Used: Read your goals'],
        [{ files: 1 }, 'Did: wrote 1 file in its computer. Used: Read your goals'],
        [{ commands: 1 }, 'Did: ran 1 command in its computer. Used: Read your goals'],
        [{ handed_over: 2 }, 'Did: gave you 2 items. Used: Read your goals'],
        [{ files: 64, commands: 80, commands_failed: 3, more: true }, 'Did: wrote at least 64 files and ran 80 commands (at least 3 failed) in its computer. Used: Read your goals'],
        [{ files: 0, commands: 5000, commands_failed: 0, more: true }, 'Did: ran 5000 commands (at least 0 failed) in its computer. Used: Read your goals'],
        // WO-073: what changed after its last command.
        [{ files: 3, commands: 2, unrun: 1, handed_over: 1 }, 'Did: wrote 3 files and ran 2 commands in its computer · changed 1 script, and after that ran no command there but git and simple ones like cat · gave you 1 item. Used: Read your goals'],
        [{ files: 300, unrun: 256, more: true }, 'Did: wrote at least 300 files in its computer · changed at least 256 scripts, and after that ran no command there. Used: Read your goals'],
        [{}, 'Used: Read your goals'],
    ];
    cases.forEach(([counts, line], at) => {
        transport.deliver(did(12 + at, counts));
        assert.equal(adapter.getSnapshot().messages[2].text, line);
    });
    // WO-081: how many of the owner's earlier messages it was given goes with the look in memory that found them, and with nothing else.
    const looked = (done, failed = 0) => ({ tool: 'memory_recall', done, asked: 0, refused: 0, failed });
    const given = (seq, tools, said) => sampleEvent(seq, seq, { kind: 'activity', state: 'success', event: { event: 'run_summary', event_id: `s-${seq}:summary`, run_id: `s-${seq}`, ts: sampleTime(seq), cell_id: 'run-a', chat: true, tools, model_calls: 3, model_calls_refused: 0, peak_input_tokens: 5000, output_tokens: 40, context_window: 16384, ...(said === undefined ? {} : { said }) } });
    for (const [at, [tools, said, line, row]] of [
        [[goals, looked(2)], 3, 'Used: Read your goals · Looked in your memory, given 3 earlier messages of yours', '2 done · given 3 earlier messages of yours'],
        [[looked(1)], 1, 'Used: Looked in your memory, given 1 earlier message of yours', '1 done · given 1 earlier message of yours'],
        [[looked(1, 1)], 2, 'Used: Looked in your memory, given 2 earlier messages of yours (1 done · 1 failed)', '1 done · 1 failed · given 2 earlier messages of yours'],
        [[looked(1)], undefined, 'Used: Looked in your memory', '1 done'],
        [[looked(1)], 0, 'Used: Looked in your memory', '1 done'],
    ].entries()) {
        transport.deliver(given(30 + at, tools, said));
        assert.equal(adapter.getSnapshot().messages[2].text, line);
        const rows = adapter.getSnapshot().threads.find(({ id }) => id === `s-${30 + at}:summary`).lanes[0].rows;
        assert.equal(rows.find(({ title }) => title === 'Looked in your memory').subtitle, row);
        assert.ok(rows.every(({ title, subtitle }) => title === 'Looked in your memory' || !subtitle.includes('earlier')));
    }
    // How full the context got on the main chat's last answer, against the declared window.
    assert.deepEqual(adapter.usage.context('main'), { tokens: 5000, window: 16384, onCpu: null, memoryLow: false, model: null, parts: null });
});
test('markup and script in tool output and agent text render as inert text (negative test)', () => {
    // Control: asked for links, the renderer makes these real.
    const raw = walk(markdown(HOSTILE_TEXT, false, { links: true }));
    assert.ok(raw.tags.includes('a'), 'the hostile text would otherwise carry live links');
    const { transport, adapter } = connected();
    replay(transport);
    const message = adapter.getSnapshot().messages.find(item => item.id === 'message-3');
    const stopped = lane(adapter, 'child-b').rows[0];
    const opened = [];
    // A chat's words are kept as they were written, and drawn with no link: live-words.test.mjs has every way they're drawn.
    assert.equal(message.text, HOSTILE_TEXT);
    const rendered = [walk(chatWords({ state: adapter.getSnapshot() }, message.text)), walk(markdown(stopped.report, true, { openArtifact: id => opened.push(id) }))];
    for (const out of rendered) {
        for (const tag of out.tags)
            assert.ok(FORMATTING.has(tag), `only formatting is built, not <${tag}>`);
        assert.deepEqual(out.hrefs, [], 'no link at all from untrusted text');
        assert.ok(out.text.includes('<script>alert("x")</script>'), 'markup is shown as the text it is');
        assert.ok(out.text.includes('<img src=x onerror="alert(1)">'));
    }
    for (const { text } of rendered) {
        assert.ok(text.includes('[Approve](https://example.invalid/approve)'), 'a link shows its real target as text');
        assert.ok(text.includes('[Open the file](artifact:sample-file)'));
    }
    assert.ok(rendered[0].tags.includes('strong') && rendered[0].tags.includes('code'), 'allowed formatting survives');
    // In a report, untrusted text is a quotation: no headings, tables or code blocks of its own.
    for (const tag of ['h1', 'h2', 'h3', 'table', 'pre', 'ul', 'ol'])
        assert.ok(!rendered[1].tags.includes(tag), `the reason cannot build a <${tag}>`);
    assert.ok(rendered[1].tags.includes('blockquote'));
    assert.deepEqual(opened, []);
    // The pending step's note is quoted the same way.
    const fresh = connected();
    fresh.transport.deliver(sampleEvent(1, 1, sampleActivity(1, 'pending', { event: 'subagent_progress', child_id: 'n', note: HOSTILE_TEXT, steps_spent: 1 })));
    const note = walk(markdown(thread(fresh.adapter).pendingSteps[0].report, true, { openArtifact: id => opened.push(id) }));
    assert.deepEqual([note.hrefs, note.tags.filter(tag => !FORMATTING.has(tag))], [[], []]);
});
test('confirmation UI: typed approve and deny, through the existing approval review', async () => {
    const { transport, adapter } = connected();
    replay(transport);
    const [card] = adapter.taskApprovals.getSnapshot();
    assert.deepEqual(card, {
        id: 'confirm-1', revision: 2, chatId: 'main', threadId: '', kind: 'tool', title: 'Hatchling asks before it continues',
        description: 'Post the shorter sample summary to the sample team space?', resource: 'This request waits for your answer until 09:10.',
        detail: 'Allow once answers this request as described, and only this version of it. Your answer is recorded once.',
        scopes: ['once'], status: 'pending', time: '09:00', askedAt: sampleTime(15), waitsUntil: sampleTime(600), report: ['Operation: Post a summary', 'From the agent, Text: The shorter sample summary.'].join(String.fromCharCode(10)), fields: [{ label: 'Operation', value: 'Post a summary', source: 'broker' }, { label: 'Text', value: 'The shorter sample summary.', source: 'agent' }],
    });
    const changes = [];
    const review = new ApprovalReview(adapter.taskApprovals, () => changes.push(1), 60000);
    const pending = review.respond(card, 'once');
    await flush();
    const sent = transport.last();
    assert.equal(sent.type, 'action');
    assert.deepEqual(sent.action, { action: 'decide', confirmation_id: 'confirm-1', revision: 2, digest: 'a'.repeat(64), decision: 'approve' });
    answer(transport, sent.request_id, { result: 'decided', confirmation_id: 'confirm-1', decision: 'approve' });
    await pending;
    assert.equal(review.state('confirm-1').phase, 'unknown', 'accepted, and waiting for the broker\'s record');
    transport.deliver(decidedEvent(17, 'approve'));
    assert.equal(adapter.taskApprovals.getSnapshot()[0].status, 'allowed-once');
    assert.equal(review.pending('main').length, 0);
    // A replayed offer of a decided confirmation is never presented again.
    transport.deliver(confirmation(18, 3));
    assert.equal(adapter.taskApprovals.getSnapshot()[0].status, 'allowed-once');
    review.dispose();
    // Deny.
    const other = connected();
    other.transport.deliver(confirmation(1, 1));
    const denying = other.adapter.taskApprovals.respond({ id: 'attempt-deny', requestId: 'confirm-1', revision: 1, decision: 'deny' });
    await flush();
    assert.equal(other.transport.last().action.decision, 'deny');
    answer(other.transport, 'attempt-deny', { result: 'decided', confirmation_id: 'confirm-1', decision: 'deny' });
    assert.deepEqual(await denying, { state: 'accepted', detail: 'Hatchling recorded your answer.' });
    other.transport.deliver(decidedEvent(2, 'deny', 1));
    assert.deepEqual(other.adapter.taskApprovals.getSnapshot().map(item => [item.status, item.resource]), [['denied', 'This request does not expire.']]);
});
test('a site offers Allow for task, sent as approve_session and shown as allowed for the task', async () => {
    const { transport, adapter } = connected();
    const site = sampleEvent(1, 1, { kind: 'confirmation', confirmation_id: 'confirm-1', revision: 1, chat_id: 'main', summary: 'Let the agent read a site', expires_at: null, digest: 'digest-1', fields: [{ label: 'Site', value: 'https://a.example', source: 'broker' }], grant_key: 'web.visit:https://a.example', scopes: ['once', 'task'] });
    transport.deliver(site);
    const [card] = adapter.taskApprovals.getSnapshot();
    assert.deepEqual(card.scopes, ['once', 'task']);
    assert.match(card.detail, /Allow for task also answers every request like it until the agent's session ends; in a chat, that's this answer/);
    const pending = adapter.taskApprovals.respond({ id: 'attempt-task', requestId: 'confirm-1', revision: 1, decision: 'task' });
    await flush();
    assert.deepEqual(transport.last().action, { action: 'decide', confirmation_id: 'confirm-1', revision: 1, digest: 'digest-1', decision: 'approve_session' });
    answer(transport, 'attempt-task', { result: 'decided', confirmation_id: 'confirm-1', decision: 'approve_session' });
    assert.deepEqual(await pending, { state: 'accepted', detail: 'Hatchling recorded your answer.' });
    transport.deliver(decidedEvent(2, 'approve_session', 1));
    assert.equal(adapter.taskApprovals.getSnapshot()[0].status, 'allowed-task');
    // A request that doesn't offer it still refuses it, before anything is sent.
    const other = connected();
    other.transport.deliver(confirmation(1, 1));
    const sent = other.transport.sent.length;
    assert.match((await other.adapter.taskApprovals.respond({ id: 'a1', requestId: 'confirm-1', revision: 1, decision: 'task' })).detail, /not offered/);
    assert.equal(other.transport.sent.length, sent, 'nothing sent');
    assert.deepEqual(other.adapter.taskApprovals.getSnapshot()[0].scopes, ['once']);
    // The broker's rejection of a decision it doesn't offer has its words.
    const third = connected();
    third.transport.deliver(site);
    const rejected = third.adapter.taskApprovals.respond({ id: 'a2', requestId: 'confirm-1', revision: 1, decision: 'task' });
    await flush();
    answer(third.transport, 'a2', { result: 'decision_rejected', confirmation_id: 'confirm-1', reason: 'not_offered' });
    assert.deepEqual(await rejected, { state: 'rejected', detail: 'This request can only be approved once, so nothing was decided.' });
});
test('a site that can be kept offers Allow always, sent as approve_always and shown as always allowed', async () => {
    const { transport, adapter } = connected();
    transport.deliver(sampleEvent(1, 1, { kind: 'confirmation', confirmation_id: 'confirm-1', revision: 1, chat_id: 'main', summary: 'Let the agent read a site', expires_at: null, digest: 'digest-1', fields: [{ label: 'Site', value: 'https://a.example', source: 'broker' }], grant_key: 'web.visit:https://a.example', scopes: ['once', 'task', 'day', 'always'] }));
    const [card] = adapter.taskApprovals.getSnapshot();
    assert.deepEqual(card.scopes, ['once', 'task', 'day', 'always']);
    assert.equal(card.grantKey, 'web.visit:https://a.example', "the broker's key");
    assert.match(card.detail, /Allow always answers every request like it, in every session, until you revoke it in Permissions\./);
    assert.match(card.detail, /Either keeps the grant web\.visit:https:\/\/a\.example\./);
    const pending = adapter.taskApprovals.respond({ id: 'attempt-always', requestId: 'confirm-1', revision: 1, decision: 'always' });
    await flush();
    assert.deepEqual(transport.last().action, { action: 'decide', confirmation_id: 'confirm-1', revision: 1, digest: 'digest-1', decision: 'approve_always' });
    answer(transport, 'attempt-always', { result: 'decided', confirmation_id: 'confirm-1', decision: 'approve_always' });
    assert.deepEqual(await pending, { state: 'accepted', detail: 'Hatchling recorded your answer.' });
    transport.deliver(decidedEvent(2, 'approve_always', 1));
    assert.equal(adapter.taskApprovals.getSnapshot()[0].status, 'allowed-always');
    // Deciding always asks the broker for its list again; and for what's
    // kept, since a decision can keep something.
    const asked = transport.sent.slice(-2).map(frame => frame.action);
    assert.deepEqual(asked, [{ action: 'manage_grants', op: { op: 'list' } }, { action: 'manage_memory', op: { op: 'list' } }]);
    // Where it isn't offered, it's refused before anything is sent.
    const other = connected();
    other.transport.deliver(sampleEvent(1, 1, { kind: 'confirmation', confirmation_id: 'confirm-1', revision: 1, chat_id: 'main', summary: 'Let the agent read a site', expires_at: null, digest: 'digest-1', fields: [], grant_key: 'web.visit:https://a.example', scopes: ['once', 'task'] }));
    assert.deepEqual(other.adapter.taskApprovals.getSnapshot()[0].scopes, ['once', 'task']);
    const before = other.transport.sent.length;
    assert.match((await other.adapter.taskApprovals.respond({ id: 'a1', requestId: 'confirm-1', revision: 1, decision: 'always' })).detail, /not offered for this request/);
    assert.equal(other.transport.sent.length, before, 'nothing sent');
});
test('what the standing grants covered is asked for on connecting and shown in Activity as its own thread', async () => {
    const { transport, adapter } = connected();
    const listing = transport.sent.find(frame => frame.type === 'action' && frame.action.action === 'list_covered');
    assert.deepEqual(listing?.action, { action: 'list_covered' }, 'asked for on connecting');
    assert.ok(!adapter.getSnapshot().threads.some(item => item.id === 'covered'), 'none until the broker answers');
    answer(transport, listing.request_id, { result: 'covered', covered: [{ key: 'web.visit:https://a.example', scope: 'always', url: 'https://a.example/x', via: 'fetch', task: 't-1', count: 1, at: '2026-11-20T08:00:00Z' }] });
    await flush();
    const covered = adapter.getSnapshot().threads.find(item => item.id === 'covered');
    assert.equal(covered?.name, 'Allowed by your standing grants');
    assert.equal(covered?.lanes[0].rows[0].title, 'https://a.example/x');
});
test('the list of covered requests isn\'t asked for again for its own call, kept as activity (#747)', async () => {
    const { transport } = connected();
    const listings = () => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'list_covered');
    answer(transport, listings()[0].request_id, { result: 'covered', covered: [] });
    await flush();
    // The broker keeps the list's own call as activity, and sends it back.
    transport.deliver(sampleEvent(2, 2, { kind: 'activity', state: 'success', event: { event: 'api_call', event_id: 'api-2', run_id: 'api', ts: sampleTime(2), caller: 'ui, uid 1000', capabilities: [], request: 'list_covered', outcome: 'served' } }));
    await flush();
    assert.equal(listings().length, 1, 'asked once, not in a loop');
    // A run's step can be one a grant covered: that asks again.
    transport.deliver(sampleEvent(3, 3, { kind: 'activity', state: 'pending', event: { event: 'subagent_progress', child_id: 'x', note: 'n', steps_spent: 1, event_id: 'e', run_id: 'run-sample-3', ts: sampleTime(3) } }));
    await flush();
    assert.equal(listings().length, 2);
});
test('a pause or resume reads the schedules again: a resume moves them on with no event of its own (WO-070)', async () => {
    const { transport, adapter } = connected();
    const scheduleLists = () => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'manage_schedule' && frame.action.op.op === 'list').length;
    const before = scheduleLists();
    const resuming = adapter.setup.resume();
    await flush();
    const asked = transport.last();
    assert.deepEqual(asked.action, { action: 'resume' });
    answer(transport, asked.request_id, { result: 'resumed', missed: [] });
    await flush();
    assert.equal(scheduleLists(), before + 1, 'the schedules are listed again');
    const reading = transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'read_setup').at(-1);
    answer(transport, reading.request_id, { result: 'setup', setup: { vault: { tier: 'file', keys: 0, codes: 0 } } });
    assert.deepEqual(await resuming, { kind: 'resumed', missed: [] });
});
test('allowed sites: the broker\'s list, loaded on connecting; revoked by the owner, and listed again', async () => {
    const { transport, adapter } = connected();
    const listing = transport.sent.find(frame => frame.type === 'action' && frame.action.action === 'manage_grants');
    assert.deepEqual(listing?.action, { action: 'manage_grants', op: { op: 'list' } }, 'asked for on connecting');
    assert.deepEqual(adapter.getSnapshot().websitePermissions, [], 'empty until the broker answers');
    assert.equal(adapter.keptLists.listed('sites'), 'unread', 'which isn’t that there are none');
    answer(transport, listing.request_id, { result: 'grants', outcome: { result: 'listed', grants: [{ key: 'web.visit:https://a.example', kind: 'web.visit', target: 'https://a.example', scope: 'always', made_at: '2026-10-20T08:00:00Z', state: 'covering' }, { key: 'web.visit:https://day.example', kind: 'web.visit', target: 'https://day.example', scope: 'day', made_at: '2026-10-20T09:00:00Z', ends_at: '2026-10-21T09:00:00Z', state: 'clock_behind' }] } });
    await flush();
    assert.deepEqual(adapter.getSnapshot().websitePermissions, [{ host: 'https://a.example', policy: 'allow', grant: { key: 'web.visit:https://a.example', scope: 'always', madeAt: '2026-10-20T08:00:00Z', endsAt: null, covering: true } }, { host: 'https://day.example', policy: 'allow', grant: { key: 'web.visit:https://day.example', scope: 'day', madeAt: '2026-10-20T09:00:00Z', endsAt: '2026-10-21T09:00:00Z', covering: false } }]);
    assert.deepEqual(await adapter.execute({ type: 'permission.website', host: 'https://b.example', policy: 'allow' }), { ok: false, message: "Allow a site from the agent's request for it, with Allow for 24 hours or Allow always." });
    const revoking = adapter.execute({ type: 'permission.website', host: 'https://a.example', policy: 'ask' });
    await flush();
    const revoke = transport.last();
    assert.deepEqual(revoke.action, { action: 'manage_grants', op: { op: 'revoke', key: 'web.visit:https://a.example' } }, 'by its key, as listed');
    answer(transport, revoke.request_id, { result: 'grants', outcome: { result: 'revoked' } });
    await flush();
    const relisting = transport.last();
    assert.deepEqual(relisting.action, { action: 'manage_grants', op: { op: 'list' } });
    answer(transport, relisting.request_id, { result: 'grants', outcome: { result: 'listed', grants: [] } });
    assert.deepEqual(await revoking, { ok: true, message: 'Revoked. The agent asks again the next time it wants a page on this site, in every task, running ones included.' });
    assert.deepEqual(adapter.getSnapshot().websitePermissions, []);
    // Every other answer is told as what it is; only revoked and not found list again.
    for (const [outcome, ok, words, relists] of [
        [{ result: 'grants', outcome: { result: 'not_found' } }, false, /no longer allowed/, true],
        [{ result: 'grants', outcome: { result: 'off' } }, false, /keeps no standing grants/, false],
        [{ result: 'grants', outcome: { result: 'failed' } }, false, /nothing was revoked/, false],
        [{ result: 'grants', outcome: { result: 'listed', grants: [] } }, false, /nothing was revoked/, false],
        [{ result: 'refused', reason: 'not_granted' }, false, /may not change the standing grants/, false],
        [{ result: 'decided', confirmation_id: 'c', decision: 'approve' }, false, /not confirmed/, false],
    ]) {
        const pending = adapter.execute({ type: 'permission.website', host: 'https://a.example', policy: 'ask' });
        await flush();
        answer(transport, transport.last().request_id, outcome);
        await flush();
        if (relists) {
            assert.deepEqual(transport.last().action.op, { op: 'list' });
            answer(transport, transport.last().request_id, { result: 'refused', reason: 'unavailable' });
        }
        const settled = await pending;
        assert.equal(settled.ok, ok);
        assert.match(settled.message, words);
    }
    // A list the broker didn't give leaves the last one as it was.
    assert.deepEqual(adapter.getSnapshot().websitePermissions, []);
    // That it couldn't be read is known, and asking again reads it.
    assert.equal(adapter.keptLists.listed('sites'), 'failed');
    const refused = adapter.keptLists.retry('sites');
    await flush();
    answer(transport, transport.last().request_id, { result: 'refused', reason: 'unavailable' });
    assert.equal(await refused, false);
    const again = adapter.keptLists.retry('sites');
    await flush();
    assert.deepEqual(transport.last().action, { action: 'manage_grants', op: { op: 'list' } });
    answer(transport, transport.last().request_id, { result: 'grants', outcome: { result: 'off' } });
    assert.deepEqual([await again, adapter.keptLists.listed('sites')], [true, 'read'], 'an install that keeps none says so');
    // Offline, nothing is sent and the owner is told.
    adapter.dispose();
    assert.equal((await adapter.execute({ type: 'permission.website', host: 'https://a.example', policy: 'ask' })).ok, false);
});
test('signed-in sites: the broker\'s list, loaded on connecting; signed out of and deleted by the owner, and listed again', async () => {
    const { transport, adapter } = connected();
    const listing = transport.sent.find(frame => frame.type === 'action' && frame.action.action === 'manage_profiles');
    assert.deepEqual(listing?.action, { action: 'manage_profiles', op: { op: 'list' } }, 'asked for on connecting');
    assert.deepEqual(adapter.getSnapshot().signedInSites, [], 'empty until the broker answers');
    const profile = { profile_id: 'profile-1', sites: ['a.example:443', 'idp.example:443'], signed_in: true, created_at: '2026-10-22T08:00:00Z', last_used: '2026-10-22T09:00:00Z' };
    answer(transport, listing.request_id, { result: 'profiles', outcome: { result: 'listed', profiles: [profile] } });
    await flush();
    assert.deepEqual(adapter.getSnapshot().signedInSites, [{ id: 'profile-1', sites: ['a.example:443', 'idp.example:443'], signedIn: true, lastUsed: '2026-10-22T09:00:00Z', signIns: [] }]);
    for (const [command, op, done, words] of [
        [{ type: 'profile.sign-out', id: 'profile-1' }, { op: 'sign_out', profile_id: 'profile-1' }, 'signed_out', /Signed out\. Its sites still open/],
        [{ type: 'profile.delete', id: 'profile-1' }, { op: 'delete', profile_id: 'profile-1' }, 'deleted', /Deleted\. The agent asks again/],
    ]) {
        const pending = adapter.execute(command);
        await flush();
        const change = transport.last();
        assert.deepEqual(change.action, { action: 'manage_profiles', op });
        answer(transport, change.request_id, { result: 'profiles', outcome: { result: done } });
        await flush();
        const relisting = transport.last();
        assert.deepEqual(relisting.action, { action: 'manage_profiles', op: { op: 'list' } });
        answer(transport, relisting.request_id, { result: 'profiles', outcome: { result: 'listed', profiles: [] } });
        const settled = await pending;
        assert.equal(settled.ok, true);
        assert.match(settled.message, words);
        assert.deepEqual(adapter.getSnapshot().signedInSites, []);
    }
    // Every other answer is told as what it is; only not found lists again.
    for (const [outcome, words, relists] of [
        [{ result: 'profiles', outcome: { result: 'deleted' } }, /not confirmed/, false],
        [{ result: 'profiles', outcome: { result: 'not_found' } }, /already gone/, true],
        [{ result: 'profiles', outcome: { result: 'off' } }, /keeps no signed-in sites/, false],
        [{ result: 'profiles', outcome: { result: 'failed' } }, /nothing changed/, false],
        [{ result: 'profiles', outcome: { result: 'listed', profiles: [] } }, /nothing changed/, false],
        [{ result: 'refused', reason: 'not_granted' }, /may not change the signed-in sites/, false],
        [{ result: 'grants', outcome: { result: 'revoked' } }, /not confirmed/, false],
    ]) {
        const pending = adapter.execute({ type: 'profile.sign-out', id: 'profile-1' });
        await flush();
        answer(transport, transport.last().request_id, outcome);
        await flush();
        if (relists) {
            assert.deepEqual(transport.last().action.op, { op: 'list' });
            answer(transport, transport.last().request_id, { result: 'refused', reason: 'unavailable' });
        }
        const settled = await pending;
        assert.equal(settled.ok, false);
        assert.match(settled.message, words);
    }
    // A list the broker didn't give leaves the last one as it was.
    assert.deepEqual(adapter.getSnapshot().signedInSites, []);
    // That it couldn't be read is known, and asking again reads it.
    assert.equal(adapter.keptLists.listed('signed-in'), 'failed');
    const refused = adapter.keptLists.retry('signed-in');
    await flush();
    answer(transport, transport.last().request_id, { result: 'refused', reason: 'unavailable' });
    assert.equal(await refused, false);
    const again = adapter.keptLists.retry('signed-in');
    await flush();
    assert.deepEqual(transport.last().action, { action: 'manage_profiles', op: { op: 'list' } });
    answer(transport, transport.last().request_id, { result: 'profiles', outcome: { result: 'off' } });
    assert.deepEqual([await again, adapter.keptLists.listed('signed-in')], [true, 'read'], 'an install that keeps none says so');
    // Offline, nothing is sent and the owner is told.
    adapter.dispose();
    assert.equal((await adapter.execute({ type: 'profile.delete', id: 'profile-1' })).ok, false);
});
test('skills: the broker\'s list, loaded on connecting; enabled at the digest shown and disabled by the owner, and listed again', async () => {
    const { transport, adapter } = connected();
    const listing = transport.sent.find(frame => frame.type === 'action' && frame.action.action === 'manage_skills');
    assert.deepEqual(listing?.action, { action: 'manage_skills', op: { op: 'list' } }, 'asked for on connecting');
    assert.deepEqual(adapter.getSnapshot().skills, [], 'empty until the broker answers');
    const digest = 'ab'.repeat(32);
    const notes = { name: 'notes', version: '1', description: 'Use when asked.', signer: 'cd'.repeat(32), digest, capabilities: [], instructions: 'SKILL.md', files: [{ path: 'SKILL.md', bytes: 8 }], state: 'waiting' };
    const web = { name: 'web', version: '2', description: 'Reads pages.', signer: 'cd'.repeat(32), digest: 'ef'.repeat(32), capabilities: ['net.egress'], program: 'main', files: [{ path: 'main', bytes: 9 }], state: 'enabled' };
    answer(transport, listing.request_id, { result: 'skills', outcome: { result: 'listed', skills: [notes, web] } });
    await flush();
    assert.deepEqual(adapter.getSnapshot().skills, [
        { name: 'notes', version: '1', description: 'Use when asked.', signer: 'cd'.repeat(32), digest, capabilities: [], instructions: 'SKILL.md', program: null, files: [{ path: 'SKILL.md', bytes: 8 }], state: 'waiting' },
        { name: 'web', version: '2', description: 'Reads pages.', signer: 'cd'.repeat(32), digest: 'ef'.repeat(32), capabilities: ['net.egress'], instructions: null, program: 'main', files: [{ path: 'main', bytes: 9 }], state: 'enabled' },
    ], 'a missing playbook or program is none');
    for (const [command, op, done, words] of [
        [{ type: 'skill.enable', name: 'notes', digest }, { op: 'enable', name: 'notes', digest }, 'enabled', /Enabled\. The agent can use it/],
        [{ type: 'skill.disable', name: 'web' }, { op: 'disable', name: 'web' }, 'disabled', /Disabled\. The agent can no longer use it/],
    ]) {
        const pending = adapter.execute(command);
        await flush();
        const change = transport.last();
        assert.deepEqual(change.action, { action: 'manage_skills', op }, 'the digest as shown');
        answer(transport, change.request_id, { result: 'skills', outcome: { result: done } });
        await flush();
        const relisting = transport.last();
        assert.deepEqual(relisting.action, { action: 'manage_skills', op: { op: 'list' } });
        answer(transport, relisting.request_id, { result: 'skills', outcome: { result: 'listed', skills: [] } });
        const settled = await pending;
        assert.equal(settled.ok, true);
        assert.match(settled.message, words);
        assert.deepEqual(adapter.getSnapshot().skills, []);
    }
    // Every other answer is told as what it is; changed and not found list again.
    for (const [outcome, words, relists] of [
        [{ result: 'skills', outcome: { result: 'disabled' } }, /not confirmed/, false],
        [{ result: 'skills', outcome: { result: 'changed' } }, /changed since you were shown it, so nothing was enabled/, true],
        [{ result: 'skills', outcome: { result: 'not_found' } }, /no longer finds this skill/, true],
        [{ result: 'skills', outcome: { result: 'off' } }, /has no skills/, false],
        [{ result: 'skills', outcome: { result: 'failed' } }, /nothing changed/, false],
        [{ result: 'skills', outcome: { result: 'listed', skills: [] } }, /nothing changed/, false],
        [{ result: 'refused', reason: 'not_granted' }, /may not change the skills/, false],
        [{ result: 'grants', outcome: { result: 'revoked' } }, /not confirmed/, false],
    ]) {
        const pending = adapter.execute({ type: 'skill.enable', name: 'notes', digest });
        await flush();
        answer(transport, transport.last().request_id, outcome);
        await flush();
        if (relists) {
            assert.deepEqual(transport.last().action.op, { op: 'list' });
            answer(transport, transport.last().request_id, { result: 'refused', reason: 'unavailable' });
        }
        const settled = await pending;
        assert.equal(settled.ok, false);
        assert.match(settled.message, words);
    }
    // A list the broker didn't give leaves the last one as it was.
    assert.deepEqual(adapter.getSnapshot().skills, []);
    // That it couldn't be read is known, and asking again reads it.
    assert.equal(adapter.keptLists.listed('skills'), 'failed');
    const refused = adapter.keptLists.retry('skills');
    await flush();
    answer(transport, transport.last().request_id, { result: 'refused', reason: 'unavailable' });
    assert.equal(await refused, false);
    const again = adapter.keptLists.retry('skills');
    await flush();
    assert.deepEqual(transport.last().action, { action: 'manage_skills', op: { op: 'list' } });
    answer(transport, transport.last().request_id, { result: 'skills', outcome: { result: 'off' } });
    assert.deepEqual([await again, adapter.keptLists.listed('skills')], [true, 'off'], 'an install that keeps none says so');
    // Offline, nothing is sent and the owner is told.
    adapter.dispose();
    assert.equal((await adapter.execute({ type: 'skill.disable', name: 'web' })).ok, false);
});
test('a list the last connection couldn\'t read is being read again on the next, and not said to have failed', async () => {
    const { transport, adapter } = connected();
    const stands = () => [...['skills', 'sites', 'signed-in'].map(list => adapter.keptLists.listed(list)), adapter.attention.listed(), adapter.goals.listed(), adapter.memoryDetails.listed(), adapter.feed.current().kind, adapter.ideas.current().kind, adapter.inbox.current().kind, adapter.agentFiles.current().kind];
    const all = kind => stands().map(() => kind);
    /** Refuses whatever is asked, until nothing more is. */
    const refuse = async (from) => {
        for (let at = from; at < transport.sent.length; at++) {
            const frame = transport.sent[at];
            if (frame.type === 'action')
                answer(transport, frame.request_id, { result: 'refused', reason: 'unavailable' });
            await flush();
        }
    };
    await refuse(0);
    assert.deepEqual(stands(), all('failed'));
    transport.drop();
    await flush();
    assert.deepEqual(stands(), all('failed'), 'not connected, nothing is being read');
    const from = transport.sent.length;
    await adapter.chatSession.reconnect();
    transport.open();
    transport.deliver(SAMPLE_WELCOME);
    assert.deepEqual(stands(), all('unread'));
    await refuse(from);
    assert.deepEqual(stands(), all('failed'));
    adapter.dispose();
});
test('sign-ins: listed by label on each signed-in site, deleted by the owner, and never added here', async () => {
    const { transport, adapter } = connected();
    const listing = action => transport.sent.find(frame => frame.type === 'action' && frame.action.action === action);
    const profile = { profile_id: 'profile-1', sites: ['a.example:443'], signed_in: true, created_at: '2026-10-22T08:00:00Z', last_used: '2026-10-22T09:00:00Z' };
    answer(transport, listing('manage_profiles').request_id, { result: 'profiles', outcome: { result: 'listed', profiles: [profile] } });
    assert.deepEqual(listing('manage_sign_ins')?.action, { action: 'manage_sign_ins', op: { op: 'list' } }, 'asked for on connecting');
    const work = { sign_in_id: 'cred-1', profile_id: 'profile-1', origin: 'https://a.example', label: 'Work', created_at: '2026-10-22T08:00:00Z' };
    const theirs = { ...work, sign_in_id: 'cred-2', profile_id: 'profile-9', label: 'Not this site' };
    answer(transport, listing('manage_sign_ins').request_id, { result: 'sign_ins', outcome: { result: 'listed', sign_ins: [work, theirs] } });
    await flush();
    assert.deepEqual(adapter.getSnapshot().signedInSites[0].signIns, [{ id: 'cred-1', label: 'Work', origin: 'https://a.example' }], 'its own, by label');
    assert.equal(adapter.signIns.store, undefined, 'a secret is never typed in the app');
    // Deleted, by the owner's command.
    const deleting = adapter.execute({ type: 'sign-in.delete', id: 'cred-1' });
    await flush();
    const deletion = transport.last();
    assert.deepEqual(deletion.action, { action: 'manage_sign_ins', op: { op: 'delete', sign_in_id: 'cred-1' } });
    answer(transport, deletion.request_id, { result: 'sign_ins', outcome: { result: 'deleted' } });
    await flush();
    answer(transport, transport.last().request_id, { result: 'sign_ins', outcome: { result: 'listed', sign_ins: [work] } });
    assert.deepEqual(await deleting, { ok: true, message: 'Deleted. The agent can no longer sign in with it.' });
    // Every other answer is told as what it is; only not found lists again.
    const others = [
        [{ result: 'sign_ins', outcome: { result: 'refused', reason: 'no_profile' } }, /nothing changed/, false],
        [{ result: 'sign_ins', outcome: { result: 'stored', sign_in: work } }, /not confirmed/, false],
        [{ result: 'sign_ins', outcome: { result: 'not_found' } }, /already gone/, true],
        [{ result: 'sign_ins', outcome: { result: 'off' } }, /keeps no sign-ins/, false],
        [{ result: 'sign_ins', outcome: { result: 'failed' } }, /nothing changed/, false],
        [{ result: 'sign_ins', outcome: { result: 'listed', sign_ins: [] } }, /nothing changed/, false],
        [{ result: 'refused', reason: 'not_granted' }, /may not change the sign-ins/, false],
        [{ result: 'profiles', outcome: { result: 'deleted' } }, /not confirmed/, false],
    ];
    for (const [outcome, words, relists] of others) {
        const pending = adapter.execute({ type: 'sign-in.delete', id: 'cred-1' });
        await flush();
        answer(transport, transport.last().request_id, outcome);
        await flush();
        if (relists) {
            assert.deepEqual(transport.last().action.op, { op: 'list' });
            answer(transport, transport.last().request_id, { result: 'refused', reason: 'unavailable' });
        }
        const settled = await pending;
        assert.equal(settled.ok, false);
        assert.match(settled.message, words);
    }
    assert.deepEqual(adapter.getSnapshot().signedInSites[0].signIns.map(item => item.label), ['Work'], 'a list the broker did not give leaves the last');
    adapter.dispose();
    assert.equal((await adapter.execute({ type: 'sign-in.delete', id: 'cred-1' })).ok, false, 'offline: nothing sent');
});
test('a site that can be kept offers Allow for 24 hours, sent as approve_day; a grant the broker could not keep is said', async () => {
    const { transport, adapter } = connected();
    transport.deliver(sampleEvent(1, 1, { kind: 'confirmation', confirmation_id: 'confirm-1', revision: 1, chat_id: 'main', summary: 'Let the agent read a site', expires_at: null, digest: 'digest-1', fields: [], grant_key: 'web.visit:https://a.example', scopes: ['once', 'task', 'day', 'always'] }));
    const [card] = adapter.taskApprovals.getSnapshot();
    assert.match(card.detail, /Allow for 24 hours answers every request like it, in every session, for 24 hours/);
    const pending = adapter.taskApprovals.respond({ id: 'attempt-day', requestId: 'confirm-1', revision: 1, decision: 'day' });
    await flush();
    assert.deepEqual(transport.last().action, { action: 'decide', confirmation_id: 'confirm-1', revision: 1, digest: 'digest-1', decision: 'approve_day' });
    answer(transport, 'attempt-day', { result: 'decided', confirmation_id: 'confirm-1', decision: 'approve_day', kept: false });
    const settled = await pending;
    assert.equal(settled.state, 'accepted');
    assert.match(settled.detail, /couldn’t keep the grant: this request is allowed once/);
    transport.deliver(decidedEvent(2, 'approve_day', 1));
    assert.equal(adapter.taskApprovals.getSnapshot()[0].status, 'allowed-day');
    // A day asks the broker for its grants again.
    assert.ok(transport.sent.some(frame => frame.type === 'action' && frame.action.action === 'manage_grants' && frame.action.op.op === 'list'));
    // A card that offers no day can't be answered with one.
    const other = connected();
    other.transport.deliver(sampleEvent(1, 1, { kind: 'confirmation', confirmation_id: 'confirm-2', revision: 1, chat_id: 'main', summary: 'Remember this?', expires_at: null, digest: 'digest-2', fields: [], grant_key: null, scopes: ['once'] }));
    assert.equal(other.adapter.taskApprovals.getSnapshot()[0].grantKey, undefined);
    const before = other.transport.sent.length;
    assert.match((await other.adapter.taskApprovals.respond({ id: 'a1', requestId: 'confirm-2', revision: 1, decision: 'day' })).detail, /not offered for this request/);
    assert.equal(other.transport.sent.length, before, 'nothing sent');
});
test('a decision is re-validated at dispatch, against the broker\'s latest state, not the card that was drawn', async () => {
    const { transport, adapter } = connected();
    transport.deliver(confirmation(1, 1));
    const drawn = adapter.taskApprovals.getSnapshot()[0];
    transport.deliver(confirmation(2, 2, 'Post a different summary?'));
    const sentBefore = transport.sent.length;
    // The review UI's own guard sees the change too...
    const review = new ApprovalReview(adapter.taskApprovals, () => undefined, 60000);
    await review.respond(drawn, 'once');
    // ...and the port refuses at dispatch even when asked directly.
    assert.deepEqual(await adapter.taskApprovals.respond({ id: 'a1', requestId: 'confirm-1', revision: 1, decision: 'once' }), { state: 'rejected', detail: 'This request changed after it was shown. Review the new version before deciding.' });
    assert.match((await adapter.taskApprovals.respond({ id: 'a2', requestId: 'confirm-1', revision: 2, decision: 'task' })).detail, /not offered/);
    assert.match((await adapter.taskApprovals.respond({ id: 'a3', requestId: 'nothing', revision: 1, decision: 'once' })).detail, /no longer waiting/);
    assert.equal(transport.sent.length, sentBefore, 'nothing stale was sent');
    // One answer per attempt, and one in flight per request.
    const first = adapter.taskApprovals.respond({ id: 'a4', requestId: 'confirm-1', revision: 2, decision: 'once' });
    assert.equal(adapter.taskApprovals.respond({ id: 'a4', requestId: 'confirm-1', revision: 2, decision: 'once' }), first);
    assert.match((await adapter.taskApprovals.respond({ id: 'a5', requestId: 'confirm-1', revision: 2, decision: 'deny' })).detail, /already on its way/);
    await flush();
    assert.equal(transport.sent.length, sentBefore + 1);
    transport.drop('gone');
    assert.equal((await first).state, 'unknown', 'a lost answer is unknown, never a rejection');
    assert.match((await adapter.taskApprovals.respond({ id: 'a6', requestId: 'confirm-1', revision: 2, decision: 'once' })).detail, /not connected/);
    review.dispose();
});
test('the broker\'s answers to a decision map to what the person sees', async () => {
    const cases = [
        [{ result: 'decision_rejected', confirmation_id: 'confirm-1', reason: 'expired' }, 'rejected', /expired/, 'expired'],
        [{ result: 'decision_rejected', confirmation_id: 'confirm-1', reason: 'unknown' }, 'rejected', /no longer has this request/, 'cancelled'],
        [{ result: 'decision_rejected', confirmation_id: 'confirm-1', reason: 'stale_revision' }, 'rejected', /changed after it was shown/, 'pending'],
        [{ result: 'decision_rejected', confirmation_id: 'confirm-1', reason: 'already_decided' }, 'rejected', /already decided, so this answer changed nothing/, 'decided'],
        [{ result: 'refused', reason: 'not_connected' }, 'rejected', /not connected to its broker/, 'pending'],
        [{ result: 'refused', reason: 'bad_request' }, 'rejected', /could not read the decision/, 'pending'],
        [{ result: 'refused', reason: 'unavailable' }, 'rejected', /cannot take decisions/, 'pending'],
        [{ result: 'refused', reason: 'not_granted' }, 'rejected', /not allowed to take decisions/, 'pending'],
        [{ result: 'message_accepted', message_id: 'm' }, 'unknown', /something other than a decision/, 'pending'],
    ];
    for (const [result, state, words, status] of cases) {
        const { transport, adapter } = connected();
        transport.deliver(confirmation(1, 1));
        const reply = adapter.taskApprovals.respond({ id: 'x', requestId: 'confirm-1', revision: 1, decision: 'once' });
        await flush();
        answer(transport, 'x', result);
        const outcome = await reply;
        assert.equal(outcome.state, state);
        assert.match(outcome.detail, words);
        assert.equal(adapter.taskApprovals.getSnapshot()[0].status, status);
        if (status !== 'pending') {
            assert.match((await adapter.taskApprovals.respond({ id: 'y', requestId: 'confirm-1', revision: 1, decision: 'once' })).detail, /no longer waiting/);
            transport.deliver(confirmation(2, 2));
            assert.equal(adapter.taskApprovals.getSnapshot()[0].status, 'pending', 'a newer revision is a new question');
        }
    }
});
test('a request the broker closes leaves the queue for good, and says how it ended', async () => {
    const closedEvent = (seq, reason) => sampleEvent(seq, seq, { kind: 'confirmation_closed', confirmation_id: 'confirm-1', revision: 1, reason });
    const decides = transport => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'decide');
    for (const [reason, status] of [['expired', 'expired'], ['withdrawn', 'cancelled']]) {
        const { transport, adapter } = connected();
        transport.deliver(confirmation(1, 1));
        assert.equal(adapter.taskApprovals.getSnapshot()[0].status, 'pending');
        transport.deliver(closedEvent(2, reason));
        assert.equal(adapter.taskApprovals.getSnapshot()[0].status, status);
        // An answer to it is never sent: the person is told it is no longer waiting.
        const late = await adapter.taskApprovals.respond({ id: 'late', requestId: 'confirm-1', revision: 1, decision: 'deny' });
        assert.equal(late.state, 'rejected');
        assert.match(late.detail, /no longer waiting/);
        assert.deepEqual(decides(transport), []);
        // Its request replayed after is not a new question.
        transport.deliver(confirmation(3, 2));
        assert.equal(adapter.taskApprovals.getSnapshot()[0].status, status);
    }
    // A fresh page replaying the stream ends in the same place: it is not waiting again.
    const fresh = connected();
    fresh.transport.deliver(confirmation(1, 1));
    fresh.transport.deliver(closedEvent(2, 'expired'));
    assert.deepEqual(fresh.adapter.taskApprovals.getSnapshot().map(item => item.status), ['expired']);
});
test('an answer to a request the broker closed under it is told as undecided, whichever word arrives first', async () => {
    const closedEvent = sampleEvent(2, 2, { kind: 'confirmation_closed', confirmation_id: 'confirm-1', revision: 1, reason: 'expired' });
    for (const eventFirst of [true, false]) {
        const { transport, adapter } = connected();
        transport.deliver(confirmation(1, 1));
        const review = new ApprovalReview(adapter.taskApprovals, () => { }, 60000);
        const [card] = adapter.taskApprovals.getSnapshot();
        const answering = review.respond(card, 'deny');
        await flush();
        const sent = transport.last();
        assert.equal(sent.action.decision, 'deny');
        if (eventFirst)
            transport.deliver(closedEvent);
        answer(transport, sent.request_id, { result: 'decision_rejected', confirmation_id: 'confirm-1', reason: 'expired' });
        if (!eventFirst)
            transport.deliver(closedEvent);
        await answering;
        assert.equal(review.pending('main').length, 0, 'the request left the queue');
        assert.deepEqual(review.notices('main').map(item => item.detail), ['This request expired before the decision arrived, so nothing was decided.']);
        assert.equal(adapter.taskApprovals.getSnapshot()[0].status, 'expired');
        review.dispose();
    }
});
test('one the broker says was decided doesn’t wait any more, though it kept no record: how isn’t known, and is said once it is', async () => {
    const { transport, adapter } = connected();
    transport.deliver(confirmation(1, 1));
    const review = new ApprovalReview(adapter.taskApprovals, () => { }, 60000);
    const listed = () => transport.sent.filter(frame => frame.action?.action === 'list_decisions'), before = listed().length;
    const answering = review.respond(review.pending()[0], 'deny');
    await flush();
    answer(transport, transport.last().request_id, { result: 'decision_rejected', confirmation_id: 'confirm-1', reason: 'already_decided' });
    await answering;
    const stands = () => [review.pending().length, adapter.taskApprovals.getSnapshot()[0].status, review.notices().map(({ isDecided, known }) => [isDecided, known])];
    assert.deepEqual(stands(), [0, 'decided', [[true, undefined]]]);
    // The broker is asked what it kept: nothing, and then how it was decided.
    assert.equal(listed().length, before + 1);
    answer(transport, listed().at(-1).request_id, { result: 'decisions', decisions: [] });
    await flush();
    assert.deepEqual(stands(), [0, 'decided', [[true, undefined]]]);
    transport.deliver(sampleEvent(2, 2, { kind: 'confirmation_decided', confirmation_id: 'confirm-1', revision: 1, decision: 'approve' }));
    assert.deepEqual(stands(), [0, 'allowed-once', [[true, 'allowed-once']]], 'the owner said no: they’re told that the yes counts');
    review.dispose();
});
test('a request says until when it waits, in the words of the day it was offered', () => {
    assert.equal(expiryWords('2026-10-07T09:10:00Z', '2026-10-07T09:00:00Z'), '09:10');
    assert.equal(expiryWords('2026-10-08T09:00:00Z', '2026-10-07T09:00:00Z'), 'tomorrow at 09:00');
    assert.equal(expiryWords('2026-10-09T09:05:00Z', '2026-10-07T09:00:00Z'), '2026-10-09 at 09:05');
    assert.equal(expiryWords('2026-10-07T09:10:00Z', 'no time'), '09:10', 'an offer with no time is read as the same day');
    const card = body => {
        const { transport, adapter } = connected();
        transport.deliver(sampleEvent(1, 0, { kind: 'confirmation', grant_key: null, scopes: ['once'], confirmation_id: 'confirm-1', revision: 1, chat_id: 'main', summary: 'Remember this about you?', digest: 'digest-1', fields: [], ...body }));
        return adapter.taskApprovals.getSnapshot()[0].resource;
    };
    assert.equal(card({ expires_at: sampleTime(24 * 60 * 60) }), 'This request waits for your answer until tomorrow at 09:00.');
    assert.equal(card({ expires_at: 'never' }), 'This request does not expire.', 'a time that cannot be read is not shown');
    assert.equal(card({ expires_at: null }), 'This request does not expire.');
});
test('approvals reconcile without resending, and an older revision never replaces a newer one', async () => {
    const { transport, adapter } = connected();
    transport.deliver(confirmation(1, 2));
    transport.deliver(confirmation(2, 1, 'An older version.'));
    assert.equal(adapter.taskApprovals.getSnapshot()[0].revision, 2);
    // A confirmation that names no chat belongs to the main one.
    transport.deliver(sampleEvent(3, 3, { kind: 'confirmation', grant_key: null, scopes: ['once'], confirmation_id: 'confirm-2', revision: 1, summary: 'A general question.', digest: 'digest-q', fields: [] }));
    // The newest leads.
    assert.deepEqual(adapter.taskApprovals.getSnapshot().map(item => [item.id, item.chatId]), [['confirm-2', 'main'], ['confirm-1', 'main']]);
    const refreshed = adapter.taskApprovals.refresh('confirm-1');
    assert.deepEqual(transport.sent.findLast(frame => frame.type === 'subscribe'), { type: 'subscribe', after_seq: 3 });
    answer(transport, transport.last().request_id, { result: 'decisions', decisions: [] });
    await refreshed;
    transport.drop();
    const count = transport.sent.length;
    await adapter.taskApprovals.refresh('confirm-1');
    assert.equal(transport.sent.length, count, 'nothing to ask while disconnected');
    let heard = 0;
    const stop = adapter.taskApprovals.subscribe(() => heard++);
    adapter.chatSession.reconnect();
    stop();
    transport.open();
    transport.deliver(SAMPLE_WELCOME);
    assert.equal(heard, 1, 'a stopped listener hears nothing more');
});
test('sending: the typed send_message action under the UI\'s request id, with honest outcomes', async () => {
    const { transport, adapter } = connected();
    const command = { type: 'chat.send', chatId: 'main', text: 'Hello' };
    const sending = adapter.chatSession.send({ id: 'send-1', command });
    assert.equal(adapter.chatSession.send({ id: 'send-1', command }), sending, 'a repeated request gets the first outcome');
    await flush();
    // The app's main chat is the broker's local channel on the wire.
    assert.deepEqual(transport.last(), { type: 'action', request_id: 'send-1', action: { action: 'send_message', chat_id: 'local', text: 'Hello' } });
    assert.equal(sentActions(transport).length, 1);
    answer(transport, 'send-1', { result: 'message_accepted', message_id: 'message-10' });
    assert.deepEqual(await sending, { state: 'accepted', messageId: 'message-10' });
    assert.deepEqual(await adapter.chatSession.checkDelivery('send-1'), { state: 'accepted', messageId: 'message-10' });
    assert.equal((await adapter.chatSession.checkDelivery('never-sent')).state, 'unknown');
    assert.match((await adapter.chatSession.send({ id: 'f', command: { type: 'chat.attach', chatId: 'main', artifactId: 'a' } })).detail, /This file is no longer available to send/);
    assert.match((await adapter.chatSession.send({ id: 'g', command: { ...command, chatId: 'gone' } })).detail, /This chat was deleted, so nothing was sent/);
    for (const [index, [result, state, words]] of [
        [{ result: 'refused', reason: 'not_connected' }, 'rejected', /not connected to its broker/],
        [{ result: 'refused', reason: 'bad_request' }, 'rejected', /could not read the message/],
        [{ result: 'refused', reason: 'unavailable' }, 'rejected', /cannot take messages/],
        [{ result: 'refused', reason: 'not_granted' }, 'rejected', /not allowed to send messages/],
        [{ result: 'decided', confirmation_id: 'c', decision: 'approve' }, 'unknown', /not confirmed/],
    ].entries()) {
        const id = `send-case-${index}`;
        const outcome = adapter.chatSession.send({ id, command });
        await flush();
        answer(transport, id, result);
        const settled = await outcome;
        assert.equal(settled.state, state);
        assert.match(settled.detail, words);
    }
    // The setting its words were written under goes with it; in one that shares now, they're the owner's again (WO-082).
    for (const [index, shares] of ['separate', 'shared', null].entries()) {
        const id = `apart-${index}`;
        const outcome = adapter.chatSession.send({ id, command, shares });
        await flush();
        assert.deepEqual(transport.last().action, { action: 'send_message', chat_id: 'local', text: 'Hello', ...(shares === null ? {} : { memory: shares }) });
        answer(transport, id, { result: 'refused', reason: 'chat_shares' });
        assert.deepEqual(await outcome, { state: 'rejected', detail: 'you wrote it while this chat was separate, and this chat shares its memory now. Send it again if you want it here.', isBack: true });
    }
    const lost = adapter.chatSession.send({ id: 'lost', command });
    await flush();
    transport.drop();
    assert.equal((await lost).state, 'unknown', 'a dropped connection is unknown, never a rejection');
    assert.match((await adapter.chatSession.send({ id: 'offline', command })).detail, /not connected to Hatchling, so nothing was sent/);
    await adapter.chatSession.retryHistory('main');
    assert.equal(transport.last().type, 'action', 'no history request while disconnected');
    let heard = 0;
    const stop = adapter.chatSession.subscribe(() => heard++);
    await adapter.chatSession.reconnect();
    stop();
    transport.open();
    transport.deliver(SAMPLE_WELCOME);
    assert.equal(heard, 1, 'a stopped listener hears nothing more');
});
/** The transport over the host: it reads at most one frame, and closes on a longer one (websocket.rs, read_frame). */
const hosted = () => {
    const { transport, adapter } = connected();
    const bytes = [];
    transport.send = text => {
        bytes.push(Buffer.byteLength(text));
        transport.sent.push(JSON.parse(text));
        if (bytes.at(-1) > 64 * 1024)
            transport.drop('The connection to Hatchling ended.');
    };
    return { transport, adapter, bytes, state: () => adapter.chatSession.getSnapshot().connection.kind };
};
test('a message longer than one may be isn’t sent, and says by how much (#1602)', async () => {
    const cases = [
        ['x'.repeat(16 * 1024 + 1), '1 character'],
        ['x'.repeat(16 * 1024 + 1240), '1,240 characters'],
        // Three bytes each: 16,386 of them, in 5,462 characters.
        ['語'.repeat(5462), '1 character'],
        [`${'x'.repeat(16 * 1024 - 3)}🌱`, '1 character'],
        // Over what the host reads at once, which would end the connection.
        ['x'.repeat(70000), '53,616 characters'],
    ];
    for (const [index, [text, by]] of cases.entries()) {
        const { transport, adapter, state } = hosted();
        void adapter.chatSession.send({ id: `long-${index}`, command: { type: 'chat.send', chatId: 'main', text } }).then(outcome => { cases[index].push(outcome); });
        await flush();
        assert.deepEqual([sentActions(transport).length, state()], [0, 'ready'], by);
        assert.deepEqual(cases[index][2], { state: 'rejected', detail: `This message is too long, by about ${by}, so it was not sent. Edit it to shorten it.` });
    }
    const { transport, adapter } = hosted();
    void adapter.chatSession.send({ id: 'whole', command: { type: 'chat.send', chatId: 'main', text: `${'語'.repeat(5461)}x` } });
    await flush();
    assert.equal(transport.last().action.action, 'send_message', 'as long as one may be is sent');
});
test('nothing over one frame is sent: the connection stands, and it’s said that nothing was sent (#1602)', async () => {
    const { transport, adapter, bytes, state } = hosted();
    const create = detail => adapter.goals.create('Learn to sail', detail, 'personal');
    void create('');
    await flush();
    // What a goal's frame has around its words: its request's id may be one longer by then.
    const room = 64 * 1024 - bytes.at(-1) - 1;
    const sent = bytes.length;
    const said = [];
    for (const detail of ['x'.repeat(room + 2), '"'.repeat(room / 2 + 2), 'é'.repeat(room / 2 + 2), '\u0001'.repeat(room / 6 + 2)])
        void create(detail).then(({ ok, message }) => { said.push([ok, message]); });
    await flush();
    assert.deepEqual([bytes.length, state()], [sent, 'ready']);
    assert.deepEqual(said, Array.from({ length: 4 }, () => [false, 'This is too long to send to Hatchling at once, so nothing was sent. Make it shorter and try again.']));
    void create('x'.repeat(room - 8));
    await flush();
    assert.ok(bytes.at(-1) <= 64 * 1024 && bytes.at(-1) > 64 * 1024 - 12, String(bytes.at(-1)));
    assert.equal(state(), 'ready');
});
test('a frame as long as the host reads is sent, and one byte more isn’t (#1602)', async () => {
    const sent = [];
    let handlers;
    const client = new LiveClient({ connect: given => { handlers = given; }, send: text => { sent.push(text); }, close() { }, wait: () => () => undefined }, 'test-ui', () => undefined);
    client.connect();
    handlers.opened();
    handlers.received(JSON.stringify(SAMPLE_WELCOME));
    const save = text => ({ action: 'manage_memory', op: { op: 'save_document', text, version: 'v1', confirm: false } });
    const around = Buffer.byteLength(encodeRequest({ type: 'action', request_id: 'r1', action: save('') }));
    const asked = sent.length;
    void client.request('r1', save('x'.repeat(64 * 1024 - around)));
    assert.deepEqual([sent.length, Buffer.byteLength(sent.at(-1))], [asked + 1, 64 * 1024]);
    const more = client.request('r2', save('x'.repeat(64 * 1024 - around + 1)));
    assert.equal(sent.length, asked + 1);
    assert.equal((await Promise.race([more, flush()]))?.kind, 'unsent');
    // One that waits for a choice of a model is refused at once, and not once that's settled.
    const settled = client.hold();
    const held = client.request('r3', { action: 'send_message', chat_id: 'local', text: 'x'.repeat(64 * 1024) });
    assert.equal((await Promise.race([held, flush()]))?.kind, 'unsent');
    settled(true);
    await flush();
    assert.equal(sent.length, asked + 1);
});
test('Stop: the typed stop_run action on the local chat, with honest outcomes (WO-051)', async () => {
    const { transport, adapter } = connected();
    const stop = () => adapter.execute({ type: 'turn.interrupt' });
    const stopped = stop();
    await flush();
    assert.deepEqual(transport.last().action, { action: 'stop_run', chat_id: 'local' });
    answer(transport, transport.last().request_id, { result: 'run_stopped', chat_id: 'local' });
    assert.deepEqual(await stopped, { ok: true, message: 'Stopped.' });
    const late = stop();
    await flush();
    answer(transport, transport.last().request_id, { result: 'nothing_to_stop', chat_id: 'local' });
    assert.deepEqual(await late, { ok: true, message: 'The agent had already finished.' });
    for (const [result, words] of [
        [{ result: 'refused', reason: 'not_connected' }, /not connected to its broker, so the agent is still working/],
        [{ result: 'refused', reason: 'bad_request' }, /no such conversation, so nothing was stopped/],
        [{ result: 'refused', reason: 'unavailable' }, /cannot stop the agent right now/],
        [{ result: 'refused', reason: 'not_granted' }, /may not stop the agent/],
        [{ result: 'message_accepted', message_id: 'm' }, /stop is not confirmed/],
    ]) {
        const outcome = stop();
        await flush();
        answer(transport, transport.last().request_id, result);
        const settled = await outcome;
        assert.equal(settled.ok, false);
        assert.match(settled.message, words);
    }
    // The broker's words in the chat say it was stopped.
    transport.deliver(sampleEvent(40, 40, { kind: 'chat_message', chat_id: 'local', message_id: 'stopped-1', author: 'system', text: 'You stopped it.' }));
    assert.deepEqual(adapter.getSnapshot().messages.filter(message => message.id === 'stopped-1').map(message => [message.kind, message.text]), [['notice', 'You stopped it.']]);
    transport.drop();
    const offline = await stop();
    assert.equal(offline.ok, false);
    assert.match(offline.message, /not connected to Hatchling/);
});
test('a new conversation: the typed new_conversation action on the local chat, never a Command, with honest outcomes', async () => {
    const { transport, adapter } = connected();
    const start = () => adapter.conversations.start('main');
    const started = start();
    await flush();
    assert.deepEqual(transport.last().action, { action: 'new_conversation', chat_id: 'local' });
    answer(transport, transport.last().request_id, { result: 'conversation_started', chat_id: 'local' });
    assert.deepEqual(await started, { ok: true, message: 'New conversation started.' });
    // Started for an idea on the Ideas page, it names the idea: the broker then knows which conversation its answer comes in.
    const forIdea = adapter.conversations.start('main', 'idea-1');
    await flush();
    assert.deepEqual(transport.last().action, { action: 'new_conversation', chat_id: 'local', idea: 'idea-1' });
    answer(transport, transport.last().request_id, { result: 'conversation_started', chat_id: 'local' });
    assert.deepEqual(await forIdea, { ok: true, message: 'New conversation started.' });
    for (const [result, words] of [
        [{ result: 'refused', reason: 'not_connected' }, /not connected to its broker, so the agent still has the last conversation/],
        [{ result: 'refused', reason: 'bad_request' }, /no such conversation/],
        [{ result: 'refused', reason: 'unavailable' }, /cannot start a new conversation right now/],
        [{ result: 'refused', reason: 'not_granted' }, /may not start a new conversation/],
        [{ result: 'message_accepted', message_id: 'm' }, /not confirmed/],
    ]) {
        const outcome = start();
        await flush();
        answer(transport, transport.last().request_id, result);
        const settled = await outcome;
        assert.equal(settled.ok, false);
        assert.match(settled.message, words);
    }
    // The second way to start one has what the owner wrote in it deleted too (WO-081): asked for in the same action, and not said to be done when it wasn't.
    const forgets = () => adapter.conversations.start('main', undefined, true);
    const gone = forgets();
    await flush();
    assert.deepEqual(transport.last().action, { action: 'new_conversation', chat_id: 'local', forget: true });
    answer(transport, transport.last().request_id, { result: 'conversation_started', chat_id: 'local' });
    assert.equal((await gone).ok, true);
    const stays = forgets();
    await flush();
    answer(transport, transport.last().request_id, { result: 'refused', reason: 'unavailable' });
    assert.deepEqual(await stays, { ok: false, message: 'Hatchling cannot start a new conversation right now, so the agent still has the last one. What you wrote in it may still be kept: look under What you’ve said, on your Memory page.' });
    // The broker's notice shows where it starts, as Hatchling's words.
    transport.deliver(sampleEvent(40, 40, { kind: 'chat_message', chat_id: 'local', message_id: 'notice-1', author: 'system', text: 'New conversation. The agent is given nothing said before this.' }));
    assert.deepEqual(adapter.getSnapshot().messages.filter(message => message.id === 'notice-1').map(message => [message.kind, message.chatId]), [['notice', 'main']]);
    transport.drop();
    const offline = await start();
    assert.equal(offline.ok, false);
    assert.match(offline.message, /not connected to Hatchling/);
});
test('what the owner has said is read as its page opens and at Hatchling’s word, and what stayed as a memory was forgotten is there (WO-081)', async () => {
    const { transport, adapter } = connected();
    const listing = async (messages) => {
        await flush();
        assert.deepEqual(transport.last().action, { action: 'manage_said', op: { op: 'list' } });
        answer(transport, transport.last().request_id, { result: 'said', outcome: { result: 'listed', on: true, count: messages.length, messages } });
        await flush();
    };
    const message = id => ({ id: `said/${id}`, at: 1793707200, chat_id: 'local', text: `m${id}` });
    let changes = 0;
    adapter.subscribe(() => { changes++; });
    void adapter.whatYouSaid.opened();
    await listing([message(2), message(1)]);
    assert.ok(changes > 0, 'the page is drawn with it');
    assert.equal(adapter.whatYouSaid.keeping().count, 2);
    transport.deliver(sampleEvent(41, 41, { kind: 'chat_message', chat_id: 'local', message_id: 'notice-2', author: 'system', text: 'Deleted the message you wrote on Nov 3, for good.' }));
    await flush();
    const list = transport.sent.findLast(frame => frame.action?.action === 'manage_said');
    answer(transport, list.request_id, { result: 'said', outcome: { result: 'listed', on: true, count: 1, messages: [message(1)] } });
    await flush();
    assert.equal(adapter.whatYouSaid.keeping().count, 1);
    const forgot = adapter.execute({ type: 'memory.delete', id: 'user/a' });
    await flush();
    answer(transport, transport.sent.findLast(frame => frame.action?.op?.op === 'forget').request_id, { result: 'memory', outcome: { result: 'forgotten', alike: 1, stayed: [message(1)] } });
    for (let tries = 0; tries < 6; tries++) {
        await flush();
        const asked = transport.last();
        if (asked.action?.action === 'manage_memory' && asked.action.op.op === 'list')
            answer(transport, asked.request_id, { result: 'memory', outcome: { result: 'listed', kept: [] } });
    }
    assert.match((await forgot).message, /One other mentions it or a part of it and is still kept/u);
    assert.deepEqual(adapter.whatYouSaid.alike().messages.map(({ words }) => words), ['m1']);
});
test('history retry asks for what came after the last event', async () => {
    const { transport, adapter } = connected();
    replay(transport, SAMPLE_EVENTS.slice(0, 3));
    await adapter.chatSession.retryHistory('main');
    assert.deepEqual(transport.sent.findLast(frame => frame.type === 'subscribe'), { type: 'subscribe', after_seq: 3 });
});
test('the adapter: product commands go to the broker or are refused, never simulated', async () => {
    const { transport, adapter } = connected();
    const sending = adapter.execute({ type: 'chat.send', chatId: 'main', text: 'Hi' });
    await flush();
    answer(transport, transport.last().request_id, { result: 'message_accepted', message_id: 'message-11' });
    assert.deepEqual(await sending, { ok: true, message: 'Sent.', id: 'message-11' });
    const refused = adapter.execute({ type: 'chat.send', chatId: 'main', text: 'Hi again' });
    await flush();
    answer(transport, transport.last().request_id, { result: 'refused', reason: 'unavailable' });
    assert.deepEqual(await refused, { ok: false, message: 'Hatchling cannot take messages right now, so it was not sent.' });
    // A port that accepts without an id still reports success, without inventing one.
    adapter.chatSession.send = async () => ({ state: 'accepted', messageId: null });
    assert.deepEqual(await adapter.execute({ type: 'chat.send', chatId: 'main', text: 'x' }), { ok: true, message: 'Sent.' });
    assert.deepEqual(await adapter.execute({ type: 'chat.read', id: 'main' }), { ok: true, message: 'Read.' });
    for (const type of ['demo.reset', 'demo.advance', 'demo.scenario'])
        assert.match((await adapter.execute({ type, step: 1, scenario: 'research' })).message, /Sample scenarios are not available/);
    for (const command of [{ type: 'artifact.create', title: 't', format: 'markdown' }, { type: 'purchase.approve', id: 'p', revision: 1, total: 1 }, { type: 'turn.resume' }])
        assert.deepEqual(await adapter.execute(command), { ok: false, message: 'Hatchling cannot do this from the app yet.' });
});
test('the snapshot is honest: only what the broker said, display preferences kept locally', async () => {
    const { transport, adapter } = connected();
    const state = adapter.getSnapshot();
    for (const key of ['skills', 'artifacts', 'goals', 'ideas', 'posts', 'purchases', 'browserTasks', 'devices', 'jobs', 'notifications', 'memory', 'connectors', 'channels', 'providers', 'permissions', 'websitePermissions', 'signedInSites', 'networkPermissions', 'approvalHistory', 'publications', 'systemEntries', 'secureItems'])
        assert.deepEqual(state[key], [], `${key} is empty, not sample data`);
    assert.deepEqual([state.version, state.spendingLimit, state.spentToday, state.settings.allowlist, state.turn, state.clock], [1, 0, 0, [], 'idle', '']);
    let heard = 0;
    adapter.subscribe(() => heard++);
    let other = 0;
    adapter.subscribe(() => other++)();
    const revision = adapter.getSnapshot().revision;
    for (const [command, field, value] of [[{ type: 'settings.theme', value: 'dark' }, 'theme', 'dark'], [{ type: 'settings.accent', value: 'blue' }, 'accent', 'blue'], [{ type: 'settings.interface-size', value: 'large' }, 'interfaceSize', 'large'], [{ type: 'settings.chat-panel', value: false }, 'keepChatPanelVisible', false]]) {
        assert.deepEqual(await adapter.execute(command), { ok: true, message: 'Changed for now: this browser isn’t keeping it.' });
        assert.equal(adapter.getSnapshot().settings[field], value);
    }
    const kept = new Map();
    globalThis.window = { localStorage: { setItem: (key, text) => kept.set(key, text) } };
    try {
        assert.deepEqual(await adapter.execute({ type: 'settings.theme', value: 'light' }), { ok: true, message: 'Saved.' });
    }
    finally {
        delete globalThis.window;
    }
    assert.equal(JSON.parse(kept.get('hatchling-preferences')).theme, 'light');
    assert.equal(heard, 5);
    assert.equal(adapter.getSnapshot().revision, revision + 5);
    assert.equal(sentActions(transport).length, 0, 'preferences never reach the broker');
    // Events no view shows yet still move the clock, and nothing else.
    replay(transport, SAMPLE_EVENTS.slice(14));
    assert.equal(adapter.getSnapshot().clock, sampleTime(17));
    adapter.dispose();
    assert.equal(transport.closes, 1);
    assert.equal(adapter.chatSession.getSnapshot().connection.kind, 'offline');
    const atDispose = heard;
    await adapter.execute({ type: 'settings.theme', value: 'light' });
    assert.equal(heard, atDispose, 'nothing is heard after dispose');
    assert.equal(other, 0, 'an unsubscribed listener hears nothing');
});
test('the client: answers match their requests, a stray answer is dropped, a waiting request is not sent twice', async () => {
    const transport = new FakeTransport();
    const events = [];
    const client = new LiveClient(transport, 'raw', event => { events.push(event.seq); return undefined; });
    client.connect();
    client.connect();
    assert.equal(transport.connects, 2, 'one still waiting for its welcome is tried again');
    client.resync();
    assert.equal(transport.sent.length, 0, 'nothing before the connection opens');
    transport.open();
    transport.deliver(SAMPLE_WELCOME);
    const action = { action: 'send_message', chat_id: 'main', text: 'x' };
    const first = client.request('r1', action);
    assert.equal(client.request('r1', action), first);
    answer(transport, 'stray', { result: 'refused', reason: 'unavailable' });
    answer(transport, 'r1', { result: 'message_accepted', message_id: 'm1' });
    assert.deepEqual(await first, { kind: 'answered', result: { result: 'message_accepted', message_id: 'm1' } });
    assert.equal(transport.sent.filter(frame => frame.type === 'action').length, 1);
    // An answer too long to send isn't a refusal: what was asked may be done (#863).
    const long = client.request('r2', action);
    answer(transport, 'r2', { result: 'refused', reason: 'too_big' });
    const said = await long;
    assert.equal(said.kind, 'unknown');
    assert.match(said.detail, /too long to send.*it may have: check/);
    const refused = client.request('r3', action);
    answer(transport, 'r3', { result: 'refused', reason: 'unavailable' });
    assert.deepEqual(await refused, { kind: 'answered', result: { result: 'refused', reason: 'unavailable' } });
    // What a side chat can't take, or one that's gone, was never done: why is in words (WO-078).
    const apart = client.request('r6', { ...action, memory: 'separate' });
    answer(transport, 'r6', { result: 'refused', reason: 'chat_shares' });
    assert.deepEqual(await apart, { kind: 'unsent', detail: 'This chat shares its memory now, so nothing was sent.', isShared: true });
    for (const [id, reason, detail] of [['r4', 'no_such_chat', 'This chat was deleted, so nothing was done.'], ['r5', 'main_chat_only', 'Only the main chat can do this, so nothing was done. Open it and try again there.']]) {
        const elsewhere = client.request(id, action);
        answer(transport, id, { result: 'refused', reason });
        assert.deepEqual(await elsewhere, { kind: 'unsent', detail });
    }
    replay(transport, SAMPLE_EVENTS.slice(0, 2));
    assert.deepEqual(events, [1, 2]);
    assert.equal(client.decision('none'), undefined);
    client.dispose();
    assert.deepEqual(client.connection(), { kind: 'offline', detail: 'The app closed its connection.' });
});
test('the runtime check accepts every typed fixture and the frames the UI sends', () => {
    for (const frame of [SAMPLE_WELCOME, ...SAMPLE_EVENTS])
        assert.ok(isUiResponse(frame), JSON.stringify(frame));
    assert.deepEqual(decodeResponse(JSON.stringify(SAMPLE_EVENTS[2])), SAMPLE_EVENTS[2]);
    for (const request of [{ type: 'hello', schema_version: 1, client: 'x' }, { type: 'subscribe', after_seq: null }, { type: 'subscribe' }, { type: 'action', request_id: 'r', action: { action: 'decide', confirmation_id: 'c', revision: 1, digest: 'd', decision: 'deny' } }])
        assert.ok(isUiRequest(JSON.parse(encodeRequest(request))), JSON.stringify(request));
});
test('the runtime check rejects whatever the generated types would not describe', () => {
    const event = SAMPLE_EVENTS[2];
    const bad = [
        null, 7, 'event', [], { ...event, type: 'evnt' }, { ...event, seq: 1.5 }, { ...event, seq: -1 }, { ...event, ts: 5 },
        { ...event, body: { ...event.body, state: 'unknown' } },
        { ...event, body: { ...event.body, event: { ...event.body.event, capabilities: ['x', 3] } } },
        { ...event, body: { ...event.body, event: { ...event.body.event, depth: 256 } } },
        { type: 'event', seq: 1, ts: sampleTime(1) },
        { ...SAMPLE_WELCOME, schema_version: '1' },
        { type: 'action_result', request_id: 'r', result: { result: 'refused', reason: 'maybe' } },
    ];
    for (const frame of bad)
        assert.equal(isUiResponse(frame), false, JSON.stringify(frame));
    assert.equal(isUiRequest({ type: 'hello', schema_version: 1 }), false);
    assert.equal(decodeResponse('{'), undefined);
});
test('the runtime check interprets each keyword exactly', () => {
    const none = {};
    assert.equal(conforms('x', true, none), true);
    assert.equal(conforms('x', false, none), false);
    assert.equal(conforms('x', { $ref: '#/$defs/Missing' }, none), false);
    assert.equal(conforms('x', { $ref: 'elsewhere#/Thing' }, { Thing: true }), false);
    assert.equal(conforms('x', { $ref: '#/$defs/constructor' }, none), false, 'only own definitions resolve');
    assert.equal(conforms(null, { type: ['string', 'null'] }, none), true);
    assert.equal(conforms(true, { type: 'boolean' }, none), true);
    assert.equal(conforms(1.5, { type: 'number' }, none), true);
    assert.equal(conforms(Infinity, { type: 'number' }, none), false);
    assert.equal(conforms({}, { type: 'array' }, none), false);
    assert.equal(conforms('x', { type: 'mystery' }, none), false);
    assert.equal(conforms(3, { minimum: 4 }, none), false);
    assert.equal(conforms(5, { maximum: 4 }, none), false);
    assert.equal(conforms(4, { minimum: 4, maximum: 4 }, none), true);
    assert.equal(conforms('3', { minimum: 4 }, none), true, 'bounds apply to numbers only');
    assert.equal(conforms('a', { oneOf: [{ type: 'string' }, { const: 'a' }] }, none), false, 'oneOf means exactly one');
    assert.equal(conforms(['a', 1], { items: { type: 'string' } }, none), false);
    assert.equal(conforms(['a'], { items: { type: 'string' } }, none), true);
    assert.equal(conforms({ a: 1 }, { required: ['b'] }, none), false);
    assert.equal(conforms({ a: 1, b: 'x' }, { properties: { a: { type: 'integer' } }, additionalProperties: false }, none), false);
    assert.equal(conforms({ a: 1, b: 'x' }, { properties: { a: { type: 'integer' } }, additionalProperties: { type: 'string' } }, none), true);
    assert.equal(conforms({ a: 1, b: 'x' }, { properties: { a: { type: 'integer' } } }, none), true, 'unknown fields are allowed, as serde allows them');
});
test('wording helpers: quotations, counts and times', () => {
    assert.equal(quoted('one\r\ntwo\n'), '> one\n> two\n> ');
    assert.deepEqual([count(1, 'step', 'steps'), count(0, 'step', 'steps')], ['1 step', '0 steps']);
    // In the person's own time zone, not UTC.
    const zone = process.env.TZ;
    try {
        const at = '2026-10-07T23:59:59Z';
        process.env.TZ = 'UTC';
        assert.equal(clockTime(at), '23:59');
        process.env.TZ = 'America/New_York';
        assert.equal(clockTime(at), '19:59');
        process.env.TZ = 'Asia/Kolkata';
        assert.equal(clockTime(at), '05:29');
    }
    finally {
        if (zone === undefined)
            delete process.env.TZ;
        else
            process.env.TZ = zone;
    }
    assert.equal(clockTime('yesterday'), '');
    assert.deepEqual([between(null, sampleTime(1)), between(sampleTime(2), sampleTime(1)), between(sampleTime(1), sampleTime(3))], [null, null, 2000]);
});
test('goals: listed into the snapshot, set and changed by the page\'s commands, closed only with an ending', async () => {
    const { transport, adapter } = connected();
    const last = op => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'manage_goals' && frame.action.op.op === op).at(-1);
    const goal = { id: 'g1', title: 'Run a 10k', detail: '', state: 'open', created_at: 1793707200, updated_at: 1793707200 };
    const list = async (goals) => {
        answer(transport, last('list').request_id, { result: 'goals', outcome: { result: 'listed', goals } });
        await flush();
    };
    assert.deepEqual(adapter.getSnapshot().goals, [], 'empty until the broker answers');
    await list([goal]);
    assert.deepEqual(adapter.getSnapshot().goals.map(item => [item.id, item.title, item.status]), [['g1', 'Run a 10k', 'open']]);
    const creating = adapter.execute({ type: 'goal.create', title: 'Read more', description: 'Twelve books', category: 'Interests', due: '2027-01-01' });
    assert.deepEqual(last('create').action, { action: 'manage_goals', op: { op: 'create', title: 'Read more', detail: 'Twelve books', category: 'interests' } });
    answer(transport, last('create').request_id, { result: 'goals', outcome: { result: 'saved', goal: { ...goal, id: 'g2', title: 'Read more' } } });
    await flush();
    await list([goal, { ...goal, id: 'g2', title: 'Read more' }]);
    assert.equal((await creating).ok, true);
    const updating = adapter.execute({ type: 'goal.update', id: 'g1', title: 'Run a half', description: 'In spring', due: '' });
    assert.deepEqual(last('update').action, { action: 'manage_goals', op: { op: 'update', id: 'g1', title: 'Run a half', detail: 'In spring' } });
    answer(transport, last('update').request_id, { result: 'goals', outcome: { result: 'rejected' } });
    assert.equal((await updating).ok, false);
    assert.match((await adapter.execute({ type: 'goal.close', id: 'g1' })).message, /reached or set aside/);
    assert.match((await adapter.execute({ type: 'goal.reopen', id: 'g1' })).message, /stays closed/);
    assert.equal(typeof adapter.goals.close, 'function');
});
test('memory: listed into the snapshot, forgotten from the page, never added there', async () => {
    const { transport, adapter } = connected();
    const last = op => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'manage_memory' && frame.action.op.op === op).at(-1);
    answer(transport, last('list').request_id, { result: 'memory', outcome: { result: 'listed', kept: [{ id: 'user/kept-1', content: 'Their cat is Biscuit.', kept_at: 1793707200, approved: true }] } });
    await flush();
    assert.deepEqual(adapter.getSnapshot().memory.map(entry => [entry.id, entry.body]), [['user/kept-1', 'Their cat is Biscuit.']]);
    const waits = () => transport.sent.filter(frame => frame.action?.action === 'manage_review').length;
    const before = waits();
    const forgetting = adapter.execute({ type: 'memory.delete', id: 'user/kept-1' });
    assert.deepEqual(last('forget').action, { action: 'manage_memory', op: { op: 'forget', id: 'user/kept-1' } });
    answer(transport, last('forget').request_id, { result: 'memory', outcome: { result: 'forgotten' } });
    await flush();
    answer(transport, last('list').request_id, { result: 'memory', outcome: { result: 'listed', kept: [] } });
    assert.equal((await forgetting).ok, true);
    assert.equal(waits(), before + 1, 'an ask to remember it may have gone too: what waits is read again');
    assert.deepEqual(adapter.getSnapshot().memory, []);
    assert.match((await adapter.execute({ type: 'memory.save', id: '', title: 't', body: 'b' })).message, /you approve its words/);
    // WO-059: a download is made on this device, and nothing is sent.
    const sent = transport.sent.length;
    const saved = await adapter.execute({ type: 'support.download', title: 'MEMORY', body: '# Memory\n' });
    assert.deepEqual(saved, { ok: true, message: 'Downloaded. Nothing was sent.', download: { filename: 'MEMORY.md', mime: 'text/markdown', text: '# Memory\n', asset: null } });
    assert.equal(transport.sent.length, sent);
});
test('a download keeps a safe file name, and refuses no name or too much', () => {
    assert.equal(downloaded('my notes/../x', 'b').download.filename, 'my-notes-..-x.md');
    assert.equal(downloaded('a'.repeat(150), 'b').download.filename, `${'a'.repeat(100)}.md`);
    assert.equal(downloaded('   ', 'b').ok, false);
    assert.equal(downloaded('t', 'x'.repeat(MAX_DOWNLOAD_CHARS)).ok, true);
    assert.deepEqual(downloaded('t', 'x'.repeat(MAX_DOWNLOAD_CHARS + 1)), { ok: false, message: 'This note can’t be downloaded.' });
});
test('the review queue: listed on connecting, decided straight with the broker, never as a Command', async () => {
    const { transport, adapter } = connected();
    const last = op => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'manage_review' && frame.action.op.op === op).at(-1);
    const item = { item_id: 'r1', proposed_by: 'memory', kind: 'remove', target: 'pref/1', change: 'Forget that they like tea.', why: 'They said they stopped.', evidence: ['chat/1'], proposed_at: '2026-11-26T12:00:00Z', state: 'waiting', decided_at: null };
    let heard = 0;
    adapter.subscribe(() => heard++);
    answer(transport, last('list').request_id, { result: 'review', outcome: { result: 'listed', items: [item] } });
    await flush();
    assert.deepEqual(adapter.review.current().entries.map(entry => [entry.id, entry.state]), [['r1', 'waiting']]);
    assert.ok(heard > 0, 'a read list is published');
    const deciding = adapter.review.decide('r1', false);
    assert.deepEqual(last('decide').action, { action: 'manage_review', op: { op: 'decide', item_id: 'r1', approve: false } });
    answer(transport, last('decide').request_id, { result: 'review', outcome: { result: 'decided', item: { ...item, state: 'rejected' } } });
    await flush();
    answer(transport, last('list').request_id, { result: 'review', outcome: { result: 'listed', items: [{ ...item, state: 'rejected' }] } });
    assert.deepEqual(await deciding, { ok: true, message: 'Rejected. Nothing changes.' });
    assert.equal(adapter.review.current().entries[0].state, 'rejected');
});
test('Hatchling\'s notice reads the review queue again, so a memory that now waits shows on an open Memory page (#776); an answer does not', async () => {
    const { transport, adapter } = connected();
    const lists = () => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'manage_review' && frame.action.op.op === 'list');
    answer(transport, lists().at(-1).request_id, { result: 'review', outcome: { result: 'listed', items: [] } });
    await flush();
    const read = lists().length;
    transport.deliver(sampleEvent(1, 1, { kind: 'chat_message', chat_id: 'local', message_id: 'a-1', author: 'agent', text: 'I asked to remember it.', run: 'run-1' }));
    assert.equal(lists().length, read, 'an answer reads nothing');
    transport.deliver(sampleEvent(2, 2, { kind: 'chat_message', chat_id: 'local', message_id: 'n-1', author: 'system', text: 'Waiting on your Memory page: “They live in Bath.”' }));
    assert.equal(lists().length, read + 1);
    const item = { item_id: 'r2', proposed_by: 'chat', kind: 'remember', target: null, change: 'They live in Bath.', why: 'Asked after reading from outside.', evidence: ['chat:local'], proposed_at: '2026-11-28T02:00:00Z', state: 'waiting', decided_at: null };
    answer(transport, lists().at(-1).request_id, { result: 'review', outcome: { result: 'listed', items: [item] } });
    await flush();
    assert.deepEqual(adapter.review.current().entries.map(entry => [entry.id, entry.kind]), [['r2', 'Something to remember about you']]);
});
test('an approval that says what approving does is labelled so; one that doesn\'t is Allow once', () => {
    const { transport, adapter } = connected();
    const card = (id, extra) => sampleEvent(1, 1, { kind: 'confirmation', grant_key: null, scopes: ['once'], confirmation_id: id, revision: 1, chat_id: 'main', summary: 'Remember this about you?', expires_at: null, digest: `digest-${id}`, fields: [{ label: 'What it would remember', value: 'Their cat is Biscuit.', source: 'agent' }], ...extra });
    transport.deliver(card('keep-1', { approve: 'Remember it' }));
    const [kept] = adapter.taskApprovals.getSnapshot();
    assert.equal(kept.approveLabel, 'Remember it');
    assert.match(kept.detail, /^Remember it answers this request as described/);
    assert.deepEqual(kept.scopes, ['once']);
    const other = connected();
    other.transport.deliver(card('plain-1', {}));
    const [plain] = other.adapter.taskApprovals.getSnapshot();
    assert.equal('approveLabel' in plain, false);
    assert.match(plain.detail, /^Allow once answers/);
});
test('a batch card lists each memory on it, in order, each with its own fields (WO-055)', () => {
    const { transport, adapter } = connected();
    const memory = (words, kind) => ({ fields: [{ label: 'What it would remember', value: words, source: 'agent' }, { label: 'What it is', value: kind, source: 'broker' }] });
    transport.deliver(sampleEvent(1, 1, { kind: 'confirmation', grant_key: null, scopes: ['once'], confirmation_id: 'keep-2', revision: 3, chat_id: 'main', summary: 'Remember these 2 things?', expires_at: null, digest: 'digest-3', fields: [{ label: 'Operation', value: 'Keep each of these.', source: 'broker' }], approve: 'Remember them', items: [memory('Pepper is a cat.', 'Something about you.'), memory('Use metric.', 'Your guidance.')] }));
    const [card] = adapter.taskApprovals.getSnapshot();
    assert.equal(card.revision, 3);
    assert.equal(card.approveLabel, 'Remember them');
    assert.deepEqual(card.items.map(fields => fields.map(field => field.value)), [['Pepper is a cat.', 'Something about you.'], ['Use metric.', 'Your guidance.']]);
    assert.equal(card.report, 'Operation: Keep each of these.\n1. From the agent, What it would remember: Pepper is a cat.\n1. What it is: Something about you.\n2. From the agent, What it would remember: Use metric.\n2. What it is: Your guidance.');
    // A card that isn't a batch has none.
    const other = connected();
    other.transport.deliver(sampleEvent(1, 1, { kind: 'confirmation', grant_key: null, scopes: ['once'], confirmation_id: 'keep-1', revision: 1, chat_id: 'main', summary: 'Remember this about you?', expires_at: null, digest: 'digest-1', fields: [{ label: 'What it would remember', value: 'Their cat is Biscuit.', source: 'agent' }], approve: 'Remember it' }));
    assert.equal('items' in other.adapter.taskApprovals.getSnapshot()[0], false);
});
test('keeping some of a batch sends the places kept on the revision shown; keeping all sends none (WO-055)', async () => {
    const { transport, adapter } = connected();
    const memory = words => ({ fields: [{ label: 'What it would remember', value: words, source: 'agent' }] });
    transport.deliver(sampleEvent(1, 1, { kind: 'confirmation', grant_key: null, scopes: ['once'], confirmation_id: 'keep-3', revision: 2, chat_id: 'main', summary: 'Remember these 3 things?', expires_at: null, digest: 'digest-2', fields: [], approve: 'Remember them', items: [memory('a'), memory('b'), memory('c')] }));
    const some = adapter.taskApprovals.respond({ id: 'k1', requestId: 'keep-3', revision: 2, decision: 'once', keep: [0, 2] });
    await flush();
    assert.deepEqual(transport.last().action, { action: 'decide', confirmation_id: 'keep-3', revision: 2, digest: 'digest-2', decision: 'approve', keep: [0, 2] });
    // The broker refusing what was kept has its words, and nothing was decided.
    answer(transport, 'k1', { result: 'decision_rejected', confirmation_id: 'keep-3', reason: 'invalid_keep' });
    const refused = await some;
    assert.equal(refused.state, 'rejected');
    assert.match(refused.detail, /Choose at least one to keep, or Deny/);
    const all = adapter.taskApprovals.respond({ id: 'k2', requestId: 'keep-3', revision: 2, decision: 'once' });
    await flush();
    assert.equal('keep' in transport.last().action, false, 'all of them: none named');
    answer(transport, 'k2', { result: 'decided', confirmation_id: 'keep-3', decision: 'approve' });
    assert.equal((await all).state, 'accepted');
});
test('each memory on a card is followed from one revision to the next, also from when there was one alone', () => {
    const operation = { label: 'Operation', value: 'Keep this in your memory.', source: 'broker' };
    const memory = (value, kind = 'Something about you.') => [{ label: 'What it would remember', value, source: 'agent' }, { label: 'What it is', value: kind, source: 'broker' }];
    let seq = 0;
    /** The broker's card on `revision`: one memory as plain fields, several as items. */
    const say = (transport, revision, ...these) => transport.deliver(sampleEvent(++seq, seq, { kind: 'confirmation', grant_key: null, scopes: ['once'], confirmation_id: 'keep-1', revision, chat_id: 'main', summary: 'Remember?', expires_at: null, digest: `digest-${revision}`, fields: these.length === 1 ? [operation, ...these[0]] : [operation], items: these.length === 1 ? [] : these.map(fields => ({ fields })) }));
    const card = adapter => adapter.taskApprovals.getSnapshot()[0], arrived = adapter => card(adapter).origins?.map(origin => origin.arrived);
    const { transport, adapter } = connected();
    say(transport, 1, memory('Has a cat.'));
    assert.equal('origins' in card(adapter), false);
    // A page that wasn't drawn meanwhile knows it all the same, and so does one that reads the log anew.
    say(transport, 2, memory('Has a cat.'), memory('Banks elsewhere.'));
    assert.deepEqual(arrived(adapter), ['first', 'later']);
    const [cat, bank] = card(adapter).origins.map(origin => origin.id);
    assert.notEqual(cat, bank);
    // Each keeps its name wherever it is. Worded anew, or of another kind, it's another; two alike are two.
    say(transport, 3, memory('Banks elsewhere.'), memory('Has a cat.', 'A fact about ongoing work.'), memory('Has a cat.'), memory('Has a cat.'));
    assert.deepEqual(arrived(adapter), ['later', 'later', 'first', 'later']);
    assert.deepEqual([card(adapter).origins[0].id, card(adapter).origins[2].id, new Set(card(adapter).origins.map(origin => origin.id)).size], [bank, cat, 4]);
    // One said again changes nothing.
    say(transport, 2, memory('Has a cat.'), memory('Banks elsewhere.'));
    assert.equal(card(adapter).revision, 3);
    // Met later than its first revision, none of it is known to have been there.
    const late = connected();
    say(late.transport, 2, memory('Has a cat.'), memory('Banks elsewhere.'));
    assert.deepEqual(arrived(late.adapter), ['unknown', 'unknown']);
    say(late.transport, 3, memory('Has a cat.'), memory('Banks elsewhere.'), memory('Likes tea.'));
    assert.deepEqual(arrived(late.adapter), ['unknown', 'unknown', 'later']);
    // Asked for together, they were all there.
    const whole = connected();
    say(whole.transport, 1, memory('Has a cat.'), memory('Likes tea.'));
    assert.deepEqual(arrived(whole.adapter), ['first', 'first']);
    // What the agent named as the broker's own line is part of what it asked: it isn't dropped.
    const named = connected(), hidden = [...memory('Has a cat.'), { label: 'Operation', value: 'Nothing at all.', source: 'agent' }];
    say(named.transport, 1, hidden);
    say(named.transport, 2, memory('Has a cat.'), hidden);
    assert.deepEqual(arrived(named.adapter), ['later', 'first']);
});
test('Hatchling\'s own word reads the schedules again: a schedule the owner approved appears', async () => {
    const { transport } = connected();
    const lists = () => transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'manage_schedule' && frame.action.op.op === 'list').length;
    const before = lists();
    transport.deliver(sampleEvent(1, 1, { kind: 'chat_message', chat_id: 'local', message_id: 'm-agent', author: 'agent', text: 'I asked you to approve it.' }));
    assert.equal(lists(), before, 'not on the agent\'s words');
    transport.deliver(sampleEvent(2, 2, { kind: 'chat_message', chat_id: 'local', message_id: 'm-system', author: 'system', text: 'Scheduled: “Stretch.”' }));
    assert.equal(lists(), before + 1);
});
test('approvals history: what was decided before the connection, as it was decided, after what\'s live', async () => {
    const { transport, adapter } = connected();
    const asked = transport.sent.find(frame => frame.type === 'action' && frame.action.action === 'list_decisions');
    assert.deepEqual(asked.action, { action: 'list_decisions', side_chats: true });
    assert.deepEqual(adapter.taskApprovals.getSnapshot(), [], 'nothing until the broker answers');
    let told = 0;
    const unsubscribe = adapter.taskApprovals.subscribe(() => { told++; });
    const record = (id, decision) => ({ confirmation_id: id, summary: 'Remember this about you?', fields: [{ label: 'What it would remember', value: 'Their cat is Biscuit.', source: 'agent' }], decision, decided_at: '2026-11-03T12:00:00Z' });
    answer(transport, asked.request_id, { result: 'decisions', decisions: [record('kept-1', 'approve'), record('kept-2', 'deny'), record('confirm-1', 'approve_always')] });
    await flush();
    assert.ok(told > 0, 'the history is told when it arrives');
    // One the stream still shows is shown once, as the broker says it was decided: its ids are never used again.
    transport.deliver(sampleEvent(1, 1, { kind: 'confirmation', confirmation_id: 'confirm-1', revision: 1, chat_id: 'main', summary: 'Let the agent read a site', expires_at: null, digest: 'digest-1', fields: [{ label: 'Site', value: 'https://a.example', source: 'broker' }], grant_key: 'web.visit:https://a.example', scopes: ['once', 'task', 'day', 'always'] }));
    const cards = adapter.taskApprovals.getSnapshot();
    assert.deepEqual(cards.map(card => [card.id, card.status]), [['confirm-1', 'allowed-always'], ['kept-1', 'allowed-once'], ['kept-2', 'denied']]);
    assert.equal(cards[1].description, 'Remember this about you?');
    assert.match(cards[1].report, /From the agent, What it would remember: Their cat is Biscuit\./);
    unsubscribe();
    // An answer that isn't the history changes nothing.
    const other = connected();
    const otherAsked = other.transport.sent.find(frame => frame.type === 'action' && frame.action.action === 'list_decisions');
    answer(other.transport, otherAsked.request_id, { result: 'refused', reason: 'not_granted' });
    await flush();
    assert.deepEqual(other.adapter.taskApprovals.getSnapshot(), []);
});
test('a folder the agent gave is a row of its own, by its name, its files and its size', () => {
    const { transport, adapter } = connected();
    const states = { offered: 'success', refused: 'failed' };
    const out = (seq, ended, name, bytes, files) => sampleEvent(seq, seq, { kind: 'activity', state: states[ended], event: { event: 'file_out', event_id: `session-1:file-out-${seq}`, run_id: 'session-1', ts: sampleTime(seq), ...(name === null ? {} : { name }), bytes, ended, ...(files === null ? {} : { files }) } });
    replay(transport, [
        out(1, 'offered', 'site', 4096, 3),
        out(2, 'offered', '../x', 10, 1),
        out(3, 'offered', null, 10, 2),
        // Only a folder kept says its files.
        out(4, 'refused', 'site', 4096, 3),
    ]);
    const rows = adapter.getSnapshot().threads[0].lanes[0].rows;
    assert.deepEqual(rows.map(row => [row.title, row.subtitle, row.status, row.icon]), [
        ['Gave you a folder', 'site, 3 files, 4 KB', 'success', 'file'],
        ['Gave you a folder', 'A folder of 1 file, 10 bytes', 'success', 'file'],
        ['Gave you a folder', 'A folder of 2 files, 10 bytes', 'success', 'file'],
        ['A file wasn’t given', 'site, 4 KB', 'failed', 'warning'],
    ]);
    assert.equal(rows[0].report, 'site, 3 files, 4 KB. Hatchling keeps it for you in its Library.');
});
test('a folder the agent gave is the app\'s own notice by its name, files and size, and the chat\'s runs reach the Library', async () => {
    const { transport, adapter } = connected();
    const folder = (fields) => ({ id: 'd'.repeat(64), name: 'site', files: 3, bytes: 4096, sha256: 'ab', kept_at: '2026-11-18T00:00:00Z', conversation: 1, left_out: { links: 0, mounts: 0, others: 0 }, ...fields });
    replay(transport, [
        sampleEvent(1, 1, { kind: 'chat_message', chat_id: 'local', message_id: 'msg-a', author: 'agent', text: 'Here it is.', run: 'run-000000000000000000000001' }),
        sampleEvent(2, 2, { kind: 'folder_offered', chat_id: 'local', message_id: 'fold-a', folder: folder({}) }),
        sampleEvent(3, 3, { kind: 'folder_offered', chat_id: 'local', message_id: 'fold-b', folder: folder({ name: '../‮x', files: 1 }) }),
    ]);
    const messages = adapter.getSnapshot().messages.filter(message => message.id.startsWith('fold-'));
    assert.deepEqual(messages.map(message => [message.id, message.kind, message.text]), [
        ['fold-a', 'notice', 'Hatchling gave you a folder: site, 3 files, 4 KB. It is kept in Hatchling’s Library.'],
        ['fold-b', 'notice', 'Hatchling gave you a folder, 1 file, 4 KB. It is kept in Hatchling’s Library.'],
    ]);
    assert.equal(adapter.agentFiles.offeredFolder('fold-a').name, 'site');
    assert.equal(adapter.agentFiles.offeredFolder('fold-b'), undefined);
    // The chat's word on runs reaches the Library: nothing until its list is read.
    assert.deepEqual(adapter.agentFiles.givenIn('msg-a'), []);
    assert.deepEqual(adapter.agentFiles.givenElsewhere(), []);
    // Then what the answer's run gave sits under it, and nothing apart.
    const standing = { files: 1, file_limit: 64, bytes: 3, byte_limit: 268435456, given: 1, given_limit: 16, off: false, files_in_all: 1, files_in_all_limit: 4096, read: 3, read_limit: 134217728, conversation: 1 };
    const file = { id: 'f'.repeat(64), name: 'report.pdf', bytes: 3, sha256: 'ab', kept_at: '2026-11-18T00:00:00Z', conversation: 1, reply: 'run-000000000000000000000001' };
    for (const frame of transport.sent.filter(frame => frame.type === 'action' && frame.action.action === 'list_library'))
        answer(transport, frame.request_id, { result: 'library', files: [file], folders: [], removed: [], standing });
    await flush();
    assert.deepEqual(adapter.agentFiles.givenIn('msg-a').map(card => card.kind === 'file' ? card.file.name : card.kind), ['report.pdf']);
    assert.deepEqual(adapter.agentFiles.givenElsewhere(), []);
});
test('a run\'s record can read what its model saw: its trace is found by the run\'s cell; no other record has one (WO-060)', async () => {
    const { transport, adapter } = connected();
    replay(transport, [sampleEvent(1, 1, { kind: 'activity', state: 'success', event: { event: 'run_summary', event_id: 's-1:summary', run_id: 's-1', ts: sampleTime(1), cell_id: 'run-a', chat: true, tools: [], model_calls: 1, model_calls_refused: 0, peak_input_tokens: 10, output_tokens: 2, context_window: 16384 } })]);
    assert.equal(adapter.runs.has('s-1:summary'), true);
    assert.equal(adapter.runs.has('s-2:summary'), false);
    adapter.runs.load('s-1:summary');
    const asked = transport.last();
    assert.deepEqual(asked.action, { action: 'manage_runs', op: { op: 'list' } });
    answer(transport, asked.request_id, { result: 'runs', outcome: { result: 'listed', runs: [] } });
    await flush();
    assert.equal(adapter.runs.current('s-1:summary').kind, 'none');
});
