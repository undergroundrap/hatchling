// The model usage the broker counted, over a fake client: read on connecting
// and after each answer, and every broker answer as a state the view can say.
import test from 'node:test';
import assert from 'node:assert/strict';
import { LiveUsage, SETTLE_MS, usageOf } from '../../dist/app/adapters/live/usage.js';
import { cachedShare, compact, costNote, dollars, dollarsText, fitNote, modelLine, monthName, parseDollars, parseTokens, spendWords, summary, tokensText, unlistedNote, unreadNote, weekday } from '../../dist/app/features/settings/usage.js';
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
const day = (date, calls = 2, extra = {}) => ({ date, calls, input_tokens: 1200, output_tokens: 300, unreported: 0, ...extra });
const REPORT = { counted: true, days: [day('2026-11-03'), day('2026-11-02', 0, { input_tokens: 0, output_tokens: 0 })], models: [{ model: 'qwen3.5:9b', calls: 2, input_tokens: 1200, output_tokens: 300 }], limits: { daily_tokens: 500000 }, spent: { today: 1500, month: 9000, month_of: '2026-11' } };
const usage = report => ({ kind: 'answered', result: { result: 'usage', usage: report } });
const flush = () => new Promise(resolve => setImmediate(resolve));
/** A usage surface; `held` collects repaints to run by hand, or they run at once. */
const surface = (answers, held = null) => {
    const client = new FakeClient(answers);
    let changes = 0;
    let serial = 0;
    const later = held === null ? run => run() : run => held.push(run);
    const live = new LiveUsage(client, () => { changes++; }, () => `r${++serial}`, later);
    return { client, live, changes: () => changes };
};
test('the broker\'s report reads in the app\'s words', () => {
    // A report from a broker that counts no costs reads as costing nothing.
    assert.deepEqual(usageOf(REPORT), {
        counted: true,
        days: [
            { date: '2026-11-03', calls: 2, inputTokens: 1200, outputTokens: 300, unreported: 0, cachedTokens: 0, costMicroUsd: 0 },
            { date: '2026-11-02', calls: 0, inputTokens: 0, outputTokens: 0, unreported: 0, cachedTokens: 0, costMicroUsd: 0 },
        ],
        models: [{ model: 'qwen3.5:9b', calls: 2, inputTokens: 1200, outputTokens: 300, cachedTokens: 0, costMicroUsd: 0, unlisted: false }],
        limits: { daily: 500000, monthly: null, dailySpend: null, monthlySpend: null },
        spent: { today: 1500, month: 9000, monthOf: '2026-11', costToday: 0, costMonth: 0 },
        pricesOf: '',
        limitsUnread: false,
        spentUnread: false,
    });
    assert.deepEqual(usageOf({ ...REPORT, limits: { daily_tokens: null, monthly_tokens: 7 } }).limits, { daily: null, monthly: 7, dailySpend: null, monthlySpend: null });
    // A spend limit of nothing is one, and what's spent is read (WO-066).
    const spending = usageOf({ ...REPORT, limits: { daily_spend_micro_usd: 0, monthly_spend_micro_usd: 100000000 }, spent: { ...REPORT.spent, cost_today_micro_usd: 4250, cost_month_micro_usd: 25000 } });
    assert.deepEqual(spending.limits, { daily: null, monthly: null, dailySpend: 0, monthlySpend: 100000000 });
    assert.deepEqual([spending.spent.costToday, spending.spent.costMonth], [4250, 25000]);
    const costed = usageOf({ ...REPORT, days: [day('2026-11-03', 2, { cost_micro_usd: 42000 })], models: [{ ...REPORT.models[0], cost_micro_usd: 42000, unlisted: true }], prices_of: '2026-12-04' });
    assert.equal(costed.days[0].costMicroUsd, 42000);
    assert.deepEqual([costed.models[0].costMicroUsd, costed.models[0].unlisted, costed.pricesOf], [42000, true, '2026-12-04']);
    // Limits, or a count, the broker couldn't read are read as said (#1022).
    const unread = usageOf({ ...REPORT, limits: {}, spent: { today: 0, month: 0, month_of: '' }, limits_unread: true, spent_unread: true });
    assert.deepEqual([unread.limitsUnread, unread.spentUnread], [true, true]);
    assert.deepEqual(unread.limits, { daily: null, monthly: null, dailySpend: null, monthlySpend: null });
});
test('limits, or a count toward them, that couldn\'t be read are said, and nothing is said when they read (#1022)', () => {
    const read = usageOf(REPORT);
    assert.equal(unreadNote(read), null);
    const limits = unreadNote({ ...read, limitsUnread: true });
    assert.equal(limits, 'Your limits couldn’t be read, so Hatchling makes no model call until they can: its log says why. Saving limits sets all four as you write them, and one left empty is no limit.');
    const spent = unreadNote({ ...read, spentUnread: true });
    assert.equal(spent, 'What’s been counted this month couldn’t all be read, so what’s used toward your limits isn’t shown, and the last days may be short. Hatchling holds back the model calls a limit needs it for: its log says why.');
    assert.equal(unreadNote({ ...read, limitsUnread: true, spentUnread: true }), `${limits} ${spent}`);
});
test('how much came from the cache is said only where some did, and never rounded up (#814)', () => {
    const read = usageOf({ ...REPORT, days: [day('2026-11-03', 2, { cached_tokens: 900 })], models: [{ ...REPORT.models[0], cached_tokens: 600 }] });
    assert.deepEqual([read.days[0].cachedTokens, read.models[0].cachedTokens], [900, 600]);
    assert.equal(summary(read.days), '2 model calls · 1.2K read (75% from cache) · 300 written');
    assert.equal(summary([...read.days, ...usageOf(REPORT).days]), '4 model calls · 2.4K read (37% from cache) · 600 written', 'a share of all that was read');
    assert.equal(modelLine({ ...read.models[0], costMicroUsd: 120000 }, '40%'), '40% · 2 calls · 50% from cache · $0.12');
    const share = (inputTokens, cachedTokens) => cachedShare({ inputTokens, cachedTokens });
    assert.equal(share(1000, 0), null);
    assert.equal(share(0, 0), null);
    assert.equal(share(0, 5), null);
    assert.equal(share(1000, 1), 'under 1%');
    assert.equal(share(1000, 10), '1%');
    assert.equal(share(1000, 999), '99%');
    assert.equal(share(1000, 1000), '100%');
    assert.equal(share(1000, 2000), '100%');
});
test('a cost says dollars and cents, rounded up, and only where something cost anything (WO-066)', () => {
    assert.equal(dollars(0), '$0.00');
    assert.equal(dollars(1), 'under $0.01');
    assert.equal(dollars(9999), 'under $0.01');
    assert.equal(dollars(10000), '$0.01');
    assert.equal(dollars(10001), '$0.02');
    assert.equal(dollars(1234567890), '$1,234.57');
    const days = usageOf(REPORT).days;
    assert.equal(summary(days), '2 model calls · 1.2K read · 300 written', 'nothing paid, no cost said');
    assert.equal(summary([{ ...days[0], costMicroUsd: 4250000 }, { ...days[1], costMicroUsd: 760000 }]), '2 model calls · 1.2K read · 300 written · $5.01');
    const model = usageOf(REPORT).models[0];
    assert.equal(modelLine(model, '100%'), '100% · 2 calls');
    assert.equal(modelLine({ ...model, costMicroUsd: 120000 }, '40%'), '40% · 2 calls · $0.12');
    assert.equal(unlistedNote([model]), null);
    assert.equal(unlistedNote([model, { ...model, model: 'gpt-7', unlisted: true }]), 'Hatchling had no price for a call to gpt-7: the model isn’t on its price list, or OpenRouter didn’t say what it charged. It was counted at the dearest listed price, so what you’re billed may be less.');
    assert.equal(unlistedNote([{ ...model, model: 'a', unlisted: true }, { ...model, model: 'b', unlisted: true }]), 'Hatchling had no price for calls to a, b: the model isn’t on its price list, or OpenRouter didn’t say what it charged. They were counted at the dearest listed price, so what you’re billed may be less.');
    const usage = usageOf({ ...REPORT, prices_of: '2026-12-04' });
    assert.equal(costNote(usage), null, 'no call cost anything');
    const paid = { ...usage, days: [{ ...usage.days[0], costMicroUsd: 1 }] };
    assert.equal(costNote(paid), 'Costs are worked out when each call is counted: at OpenAI’s and Anthropic’s list prices as this version of Hatchling has them (of December 4, 2026), and at what OpenRouter says it charged.');
    assert.equal(costNote({ ...paid, pricesOf: '' }), null);
});
test('usage is read once each time the connection opens, and is unread until then', async () => {
    const { client, live, changes } = surface([usage(REPORT), usage({ ...REPORT, counted: false })]);
    assert.deepEqual(live.current(), { kind: 'unread' });
    client.set('ready');
    client.set('ready');
    await flush();
    assert.deepEqual(client.sent, [{ action: 'read_usage' }], 'once while it stays open');
    assert.equal(live.current().kind, 'read');
    assert.equal(live.current().usage.days[0].inputTokens, 1200);
    assert.equal(changes(), 1);
    client.set('offline');
    client.set('ready');
    await flush();
    assert.equal(client.sent.length, 2, 'again after it reopens');
    assert.equal(live.current().usage.counted, false);
});
test('an answer from the agent or Hatchling reads it again; the owner\'s own message does not', async () => {
    const { client, live } = surface([usage(REPORT), usage(REPORT)]);
    const message = author => ({ author, chat_id: 'local', message_id: 'm1', text: 'hi' });
    live.observeStep({ kind: 'agent_step', tool: null, tokens: 9 });
    live.observe(message('user'));
    assert.equal(client.sent.length, 0);
    assert.equal(live.written('main'), 9, 'a message from the owner ends no run');
    // Either may be a schedule's, while the run answering the owner goes on (#1415).
    live.observe(message('agent'));
    live.observe(message('system'));
    assert.equal(live.written('main'), 9, 'a reply ends no run by itself');
    live.observeStatus('idle', '');
    assert.equal(live.written('main'), null, 'also when it wasn’t heard to begin');
    live.observeStatus('working', 'One');
    live.observeStep({ kind: 'agent_step', tool: null, tokens: 9 });
    // Waiting for the owner, and going on, it's the same run.
    live.observeStatus('awaiting_approval', '');
    live.observeStatus('working', 'One');
    assert.equal(live.written('main'), 9);
    live.observeStatus('working', 'Two');
    assert.equal(live.written('main'), null, 'the next message is another run’s');
    live.observeStep({ kind: 'agent_step', tool: null, tokens: 5 });
    live.observeStatus('idle', '');
    assert.equal(live.written('main'), null, 'the broker says when it’s over');
    await flush();
    assert.equal(client.sent.length, 2);
});
test('a read that fails says why', async () => {
    const { live } = surface([
        { kind: 'failed', detail: 'Not connected.' },
        { kind: 'answered', result: { result: 'refused', reason: 'not_granted' } },
        { kind: 'answered', result: { result: 'grants', outcome: { result: 'off' } } },
    ]);
    await live.refresh();
    assert.deepEqual(live.current(), { kind: 'failed', detail: 'Not connected.' });
    await live.refresh();
    assert.deepEqual(live.current(), { kind: 'failed', detail: 'This connection may not read the usage.', refused: 'may-not' });
    await live.refresh();
    assert.deepEqual(live.current(), { kind: 'failed', detail: 'Hatchling answered with something else.' });
});
test('the view says counts short, days by weekday, and a span in one line', () => {
    assert.equal(compact(950), '950');
    assert.equal(compact(48200), '48.2K');
    assert.equal(compact(1250000), '1.3M');
    assert.equal(weekday('2026-11-03'), 'Tue');
    assert.equal(weekday('not a date'), 'not a date');
    const days = usageOf(REPORT).days;
    assert.equal(summary(days.slice(1)), 'No model calls.');
    assert.equal(summary(days), '2 model calls · 1.2K read · 300 written');
    assert.equal(summary([{ ...days[0], calls: 1, unreported: 1 }]), '1 model call · 1.2K read · 300 written · 1 call didn’t report usage');
});
test('limits are set as the broker words them, and answered with the usage', async () => {
    const answered = { ...REPORT, limits: { monthly_tokens: 2000000 } };
    const { client, live, changes } = surface([usage(answered), usage(REPORT)]);
    const none = { daily: null, monthly: null, dailySpend: null, monthlySpend: null };
    const set = await live.setLimits({ ...none, monthly: 2000000 });
    assert.deepEqual(client.sent, [{ action: 'set_usage_limits', limits: { monthly_tokens: 2000000 } }]);
    assert.deepEqual(set, { ok: true, message: 'Limits saved. Hatchling checks them before every model call.' });
    assert.deepEqual(live.current().usage.limits, { ...none, monthly: 2000000 });
    assert.equal(changes(), 1);
    const cleared = await live.setLimits(none);
    assert.deepEqual(client.sent[1], { action: 'set_usage_limits', limits: {} });
    assert.deepEqual(cleared, { ok: true, message: 'No limits now.' });
    const all = surface([usage(REPORT)]);
    await all.live.setLimits({ daily: 5, monthly: 9, dailySpend: 0, monthlySpend: 100000000 });
    assert.deepEqual(all.client.sent, [{ action: 'set_usage_limits', limits: { daily_tokens: 5, monthly_tokens: 9, daily_spend_micro_usd: 0, monthly_spend_micro_usd: 100000000 } }]);
    // A spend limit alone is a limit, $0 too.
    const spend = surface([usage(REPORT)]);
    assert.deepEqual(await spend.live.setLimits({ ...none, dailySpend: 0 }), { ok: true, message: 'Limits saved. Hatchling checks them before every model call.' });
    assert.deepEqual(spend.client.sent, [{ action: 'set_usage_limits', limits: { daily_spend_micro_usd: 0 } }]);
});
test('limits that weren\'t set say why, and leave the usage as it was', async () => {
    const refused = reason => ({ kind: 'answered', result: { result: 'refused', reason } });
    const { live, changes } = surface([
        { kind: 'failed', detail: 'Not connected.' },
        refused('bad_request'),
        refused('unavailable'),
        refused('not_granted'),
        refused('not_connected'),
        { kind: 'answered', result: { result: 'grants', outcome: { result: 'off' } } },
    ]);
    const said = [];
    for (let attempt = 0; attempt < 6; attempt++) {
        const result = await live.setLimits({ daily: 1, monthly: null, dailySpend: null, monthlySpend: null });
        assert.equal(result.ok, false);
        said.push(result.message);
    }
    assert.deepEqual(said, [
        'Not connected.',
        'Hatchling didn’t take those limits: a token limit is a whole number of tokens, from 1 to a quadrillion, and a spend limit is from $0 to a billion dollars.',
        'Hatchling couldn’t keep the limits. It counts usage only when scheduling is on; its log says if a write failed.',
        'This connection may not set the limits.',
        'Not connected.',
        'Hatchling answered with something else.',
    ]);
    assert.deepEqual(live.current(), { kind: 'unread' });
    assert.equal(changes(), 0);
});
const run = (chat, calls, peak, window, extra = {}) => ({ event: 'run_summary', event_id: 'e', ts: 't', run_id: 'r', cell_id: 'c', chat, tools: [], model_calls: calls, model_calls_refused: 0, peak_input_tokens: peak, output_tokens: 1, context_window: window, ...extra });
test('the context is a chat answer\'s largest prompt: background work and runs without a model call don\'t move it', () => {
    const { live, changes } = surface([]);
    assert.equal(live.context('main'), null);
    live.observeRun({ event: 'api_call', event_id: 'e', ts: 't', run_id: 'api', caller: 'ui', capabilities: [], request: 'hello', outcome: 'served' });
    live.observeRun(run(false, 3, 9000, null));
    live.observeRun(run(true, 0, 0, null));
    assert.equal(live.context('main'), null);
    assert.equal(changes(), 0);
    // One from before a summary named its chat is the main chat's.
    live.observeRun(run(true, 2, 5500, 16384));
    assert.deepEqual(live.context('main'), { tokens: 5500, window: 16384, onCpu: null, memoryLow: false, model: null, parts: null });
    live.observeRun({ ...run(true, 1, 700, null), context_window: undefined });
    assert.deepEqual(live.context('main'), { tokens: 700, window: null, onCpu: null, memoryLow: false, model: null, parts: null });
    live.observeRun({ ...run(true, 1, 700, 131072), model_on_cpu: 900000000, memory_low: true });
    assert.deepEqual(live.context('main'), { tokens: 700, window: 131072, onCpu: 900000000, memoryLow: true, model: null, parts: null });
    assert.equal(changes(), 3);
});
test('each chat has its own last answer\'s context, with the model and what filled it (WO-056)', () => {
    const { live } = surface([]);
    const parts = { system: 30, tools: 20, memory: 10, conversation: 40 };
    live.observeRun(run(true, 1, 100, 65536, { chat_id: 'local', model: 'gemma4:12b', context_parts: parts }));
    live.observeRun(run(true, 1, 4000, 65536, { chat_id: 'side-1', model: 'qwen3.5:9b', context_parts: null }));
    assert.deepEqual(live.context('main'), { tokens: 100, window: 65536, onCpu: null, memoryLow: false, model: 'gemma4:12b', parts });
    assert.deepEqual(live.context('side-1'), { tokens: 4000, window: 65536, onCpu: null, memoryLow: false, model: 'qwen3.5:9b', parts: null });
    assert.equal(live.context('side-2'), null, 'a chat with no answer yet has none');
});
test('a burst of run summaries, as a replay brings, repaints once when it settles (WO-056)', () => {
    const held = [];
    const { live, changes } = surface([], held);
    for (const peak of [100, 200, 300])
        live.observeRun(run(true, 1, peak, 1000));
    assert.equal(changes(), 0, 'not on each one');
    assert.equal(held.length, 1, 'one repaint waits');
    assert.equal(live.context('main').tokens, 300, 'the newest is held already');
    held.shift()();
    assert.equal(changes(), 1);
    live.observeRun(run(true, 1, 400, 1000));
    assert.equal(held.length, 1, 'a later one waits again');
    held.shift()();
    assert.equal(changes(), 2);
});
test('without a timer given, the repaint waits for the burst to settle', async () => {
    const client = new FakeClient([]);
    let changes = 0;
    const live = new LiveUsage(client, () => { changes++; }, () => 'r1');
    live.observeRun(run(true, 1, 100, 1000));
    assert.equal(changes, 0);
    await new Promise(resolve => setTimeout(resolve, SETTLE_MS + 20));
    assert.equal(changes, 1);
});
test('the owner is told when the model ran partly on the CPU, or the computer was low on memory', () => {
    const context = (onCpu, memoryLow) => ({ tokens: 5000, window: 32768, onCpu, memoryLow });
    assert.equal(fitNote(context(null, false)), null);
    assert.equal(fitNote(context(0, false)), null);
    assert.equal(fitNote(context(99999999, false)), null, 'too little to feel');
    assert.equal(fitNote(context(100000000, false)), 'Part of the model (0.1 GB) ran on the CPU, so answers are slower. Something else may be using the GPU’s memory, or the model’s window is large for it.');
    assert.equal(fitNote(context(null, true)), 'This computer was low on memory: closing other programs keeps Hatchling quick.');
    assert.equal(fitNote(context(900000000, true)), 'Part of the model (0.9 GB) ran on the CPU, so answers are slower. Something else may be using the GPU’s memory, or the model’s window is large for it. This computer was low on memory: closing other programs keeps Hatchling quick.');
});
test('a limit reads as the owner writes it, and shows short', () => {
    assert.equal(parseTokens(''), null);
    assert.equal(parseTokens('   '), null);
    assert.equal(parseTokens('500000'), 500000);
    assert.equal(parseTokens('500,000'), 500000);
    assert.equal(parseTokens('500K'), 500000);
    assert.equal(parseTokens(' 1.5m '), 1500000);
    assert.equal(parseTokens('2B'), 2000000000);
    assert.equal(parseTokens('1000000000000000'), 1e15);
    for (const not of ['0', '-5', 'abc', '5 tokens', '1e3', '1000000000000001', '2KB', '.5'])
        assert.equal(parseTokens(not), undefined, not);
    assert.equal(tokensText(null), '');
    assert.equal(tokensText(500000), '500K');
    assert.equal(tokensText(2000000), '2M');
    assert.equal(tokensText(3000000000), '3B');
    assert.equal(tokensText(1500000), '1500K');
    assert.equal(tokensText(1234), '1234');
    for (const limit of [1, 999, 1000, 1500000, 2000000, 1e15])
        assert.equal(parseTokens(tokensText(limit)), limit, String(limit));
    assert.equal(monthName('2026-11'), 'November');
    assert.equal(monthName('not a month'), 'This month');
});
test('a spend limit reads in dollars as the owner writes them, to a millionth, and nothing is one (WO-066)', () => {
    assert.equal(parseDollars(''), null);
    assert.equal(parseDollars('  '), null);
    assert.equal(parseDollars('0'), 0);
    assert.equal(parseDollars('$0'), 0);
    assert.equal(parseDollars('100'), 100000000);
    assert.equal(parseDollars(' $1,000 '), 1000000000);
    assert.equal(parseDollars('12.5'), 12500000);
    assert.equal(parseDollars('0.000001'), 1);
    assert.equal(parseDollars('1000000000'), 1e15);
    assert.equal(parseDollars('1,000,000.5'), 1000000500000);
    // A comma is read only between thousands: a decimal comma isn't a limit 100 times higher.
    for (const not of ['-5', 'abc', '$', '1e3', '12.', '.5', '0.0000001', '1000000000.01', '10 dollars', '$$5', '5$', '12,50', '1,00', '1000,000', ',100', '100,', '1_000', '1 000'])
        assert.equal(parseDollars(not), undefined, not);
    assert.equal(dollarsText(null), '');
    assert.equal(dollarsText(0), '0');
    assert.equal(dollarsText(100000000), '100');
    assert.equal(dollarsText(12500000), '12.50');
    assert.equal(dollarsText(12345678), '12.345678');
    assert.equal(dollarsText(1), '0.000001');
    for (const limit of [0, 1, 10000, 12500000, 100000000, 1e15])
        assert.equal(parseDollars(dollarsText(limit)), limit, String(limit));
});
test('a spend meter says how much of its limit is spent, and what reaching it means', () => {
    assert.deepEqual(spendWords(4250000, 100000000, 'the 1st'), { used: '$4.25 of $100', reached: false, said: 'The limit turns on the 1st.' });
    assert.deepEqual(spendWords(12500001, 12500000, 'midnight'), { used: '$12.51 of $12.50', reached: true, said: 'Spend limit reached. Hatchling won’t call a paid model until midnight, unless you raise it.' });
    assert.deepEqual(spendWords(12500000, 12500000, 'midnight').reached, true, 'reached at it');
    assert.deepEqual(spendWords(0, 0, 'midnight'), { used: '$0.00 of $0', reached: true, said: 'A spend limit of $0: Hatchling makes no paid model calls.' });
    assert.equal(spendWords(1234570000, 5000000000, 'the 1st').used, '$1,234.57 of $5,000', 'a limit grouped as what\u2019s spent is');
    assert.equal(spendWords(0, 1234500000, 'the 1st').used, '$0.00 of $1,234.50');
    assert.equal(spendWords(0, 100000000, 'midnight').said, 'The limit turns at midnight.');
});
test('what a working run model has written is kept from its steps, for the main chat alone, until its answer (#775)', () => {
    const { live } = surface([]);
    assert.equal(live.written('main'), null, 'none before its first reply');
    live.observeStep({ kind: 'agent_step', tool: null });
    assert.equal(live.written('main'), null);
    live.observeStep({ kind: 'agent_step', tool: null, tokens: 7 });
    live.observeStep({ kind: 'agent_step', tool: 'room' });
    assert.equal(live.written('main'), 7, 'a step that says nothing keeps what was said');
    live.observeStep({ kind: 'agent_step', tool: null, tokens: 2140 });
    assert.equal(live.written('main'), 2140);
    assert.equal(live.written('side-1'), null);
});
test("a streamed reply's estimates move the count and the wait, and the call's real count replaces them, never added to (WO-064)", () => {
    const { live } = surface([]);
    live.observeStep({ kind: 'agent_step', tool: null, tokens: 40 }, '2026-11-30T18:00:00Z');
    live.observeStep({ kind: 'agent_step', tool: null }, '2026-11-30T18:00:05Z');
    live.observeStep({ kind: 'agent_step', tool: null, tokens: 52, estimated: true }, '2026-11-30T18:00:30Z');
    assert.deepEqual([live.written('main'), live.waitingSince('main')], [52, '2026-11-30T18:00:30Z'], 'the run so far, from its last event');
    live.observeStep({ kind: 'agent_step', tool: null, tokens: 97, estimated: true }, '2026-11-30T18:01:20Z');
    assert.deepEqual([live.written('main'), live.waitingSince('main')], [97, '2026-11-30T18:01:20Z'], 'a minute and more after the call began, the model is not quiet');
    live.observeStep({ kind: 'agent_step', tool: null, tokens: 91 }, '2026-11-30T18:01:21Z');
    assert.equal(live.written('main'), 91, "the call's real count, in the estimate's place");
    live.observeStep({ kind: 'agent_step', tool: null, tokens: 12, estimated: true }, '2026-11-30T18:02:00Z');
    live.observeStep({ kind: 'agent_step', tool: null, tokens: 0 }, '2026-11-30T18:02:01Z');
    assert.equal(live.written('main'), null, 'a count taken back to none shows nothing');
    assert.equal(live.written('side-1'), null, "the main chat's alone");
});
test("a run waits on its model from the broker's time of the model's step, not while loading, after a tool, or once it answers (#872)", async () => {
    const { live } = surface([usage(REPORT)]);
    assert.equal(live.waitingSince('main'), null, 'none before any step');
    live.observeStep({ kind: 'agent_step', tool: null }, '2026-11-30T18:00:00Z');
    assert.equal(live.waitingSince('main'), '2026-11-30T18:00:00Z');
    assert.equal(live.waitingSince('side-1'), null, "the main chat's alone");
    live.observeStep({ kind: 'agent_step', tool: null, tokens: 40 }, '2026-11-30T18:00:20Z');
    assert.equal(live.waitingSince('main'), '2026-11-30T18:00:20Z', 'a reply starts the next wait');
    live.observeStep({ kind: 'agent_step', tool: 'room' }, '2026-11-30T18:00:30Z');
    assert.equal(live.waitingSince('main'), null, 'a tool is not the model');
    live.observeStep({ kind: 'agent_step', tool: null, loading: 'gemma4:12b' }, '2026-11-30T18:00:40Z');
    assert.equal(live.waitingSince('main'), null, 'loading is said as loading');
    live.observeStep({ kind: 'agent_step', tool: null, busy: true }, '2026-11-30T18:00:50Z');
    assert.equal(live.waitingSince('main'), null, 'busy is said as busy (#1066)');
    live.observeStep({ kind: 'agent_step', tool: null }, '2026-11-30T18:01:00Z');
    live.observe({ author: 'user', chat_id: 'local', message_id: 'm2', text: 'more' });
    assert.equal(live.waitingSince('main'), '2026-11-30T18:01:00Z', "the owner's message ends no wait");
    live.observe({ author: 'agent', chat_id: 'local', message_id: 'm3', text: 'done' });
    assert.equal(live.waitingSince('main'), '2026-11-30T18:01:00Z', 'nor does a reply, which may be a schedule’s (#1415)');
    live.observeStatus('working', 'more');
    assert.equal(live.waitingSince('main'), null, 'the broker’s word that the run is over does');
    live.observeStep({ kind: 'agent_step', tool: null });
    assert.equal(live.waitingSince('main'), null, 'a step with no time starts none');
    await flush();
});
/** The time `second` seconds into a run, as the broker says it. */
const at = second => new Date(Date.parse('2026-12-23T10:00:00Z') + second * 1000).toISOString();
/** What a run asks at `second`, which its broker waits `minutes` for. */
const ask = (id, second, minutes = 15, more = {}) => [{ kind: 'confirmation', confirmation_id: id, revision: 1, chat_id: null, expires_at: minutes === null ? null : at(second + minutes * 60), ...more }, at(second)];
test('a run waits for the owner from what it asks till it’s answered, and how long it did is kept till the next begins', () => {
    const { live } = surface([]);
    const is = chat => [live.isAsking(chat), live.askedFor(chat)];
    assert.deepEqual(is('main'), [false, 0], 'nothing is known of a run yet');
    live.observeStatus('working', 'Look it up');
    live.observeStep({ kind: 'agent_step', tool: 'web' }, at(3));
    live.observeAsked(...ask('a', 5));
    assert.deepEqual(is('main'), [true, 0]);
    live.observeAnswered('b', at(6));
    assert.equal(live.isAsking('main'), true, 'another was answered');
    // Asked again as it is now, and with one more, it has waited since the first.
    live.observeAsked(...ask('a', 10, 15, { revision: 2 }));
    live.observeAsked(...ask('b', 20));
    live.observeAnswered('a', at(25));
    assert.equal(live.isAsking('main'), true);
    live.observeAnswered('b', at(65));
    assert.deepEqual(is('main'), [false, 60000]);
    // No answer came, and the agent was told so: it goes on, and what it asked stays on the page.
    live.observeAsked(...ask('c', 100));
    live.observeStep({ kind: 'agent_step', tool: null }, at(130));
    assert.deepEqual(is('main'), [false, 90000]);
    live.observeAnswered('c', at(500));
    assert.deepEqual(is('main'), [false, 90000], 'it had gone on by then');
    live.observeStatus('working', 'Look it up');
    assert.deepEqual(is('main'), [false, 90000], 'the same run still');
    live.observeStep({ kind: 'agent_step', tool: 'web' }, at(501));
    live.observeAsked(...ask('d', 502));
    live.observeStatus('idle', '');
    assert.deepEqual(is('main'), [false, 0], 'over, it waits for nothing');
    live.observeStatus('working', 'And this');
    assert.deepEqual(is('main'), [false, 0]);
});
test('only what a run waits for holds it up: not what is kept, built or scheduled once it’s approved, nor what another run asks', () => {
    const { live } = surface([]);
    const asked = (...one) => { live.observeStatus('idle', ''); live.observeStatus('working', 'x'); live.observeAsked(...ask(...one)); return live.isAsking('main'); };
    assert.equal(asked('a', 5), true);
    assert.equal(asked('b', 5, 60), true, 'an hour is the most');
    assert.equal(asked('c', 5, 24 * 60), false, 'something to build');
    assert.equal(asked('d', 5, null), false);
    assert.equal(asked('e', 5, 10, { approve: 'Schedule it' }), false, 'due in ten minutes');
    assert.equal(asked('f', 5, 15, { chat_id: 'chat-taxes' }), false);
    assert.equal(live.isAsking('chat-taxes'), true, 'its own chat’s');
    live.observeStatus('working', 'y');
    live.observeStep({ kind: 'agent_step', tool: null }, at(8));
    live.observeAsked(...ask('g', 9));
    assert.equal(live.isAsking('main'), false, 'this run is at its model, so another asks');
});
test('how long a run waited isn’t said where the app can’t tell', async () => {
    const { client, live } = surface([usage(REPORT), usage(REPORT)]);
    client.set('ready');
    const begin = () => { live.observeStatus('idle', ''); live.observeStatus('working', 'x'); live.observeAsked(...ask('a', 5)); };
    const again = () => { client.set('reconnecting'); client.set('ready'); };
    begin();
    again();
    assert.equal(live.isAsking('main'), true);
    live.observeAnswered('a', at(65));
    assert.equal(live.askedFor('main'), 60000, 'the answer is heard with its own time');
    live.observeAsked(...ask('b', 100));
    live.observeStep({ kind: 'agent_step', tool: null }, at(101));
    assert.equal(live.askedFor('main'), 61000, 'asked since, it’s known again');
    client.answers.push(usage(REPORT));
    begin();
    again();
    live.observeStep({ kind: 'agent_step', tool: null }, at(600));
    assert.equal(live.askedFor('main'), null, 'it went on while nobody here heard it');
    live.observeStep({ kind: 'agent_step', tool: 'web' }, at(601));
    live.observeAsked(...ask('c', 602));
    live.observeAnswered('c', at(603));
    assert.equal(live.askedFor('main'), null, 'nor does it come to be known');
    begin();
    live.observeStep({ kind: 'agent_step', tool: null });
    assert.equal(live.askedFor('main'), null, 'a step with no time');
    begin();
    live.observeAnswered('a', at(1));
    assert.equal(live.askedFor('main'), 0, 'a clock set back takes nothing off');
    await flush();
});
