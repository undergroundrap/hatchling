// The model usage the broker counted, read when the connection opens and again
// after each answer the agent gives, since every answer is model calls. The
// counts are the broker's, never this app's guess: until it answers there are
// none. The owner's limits are set here, and answered with the usage as it
// then stands.
import { refusalOf } from '../../session/refusal.js';
import type { LiveClient, Refusal } from './client.js';
import type { ActivityEvent, AgentState, ChatMessage, ConfirmationRequest, UsageReport } from './protocol/generated.js';
import type { CommandResult } from '../../protocol/models.js';
import { MAIN_CHAT, appChat } from './chat-id.js';
import type { ContextUse, Usage, UsageLimits, UsagePort, UsageState } from '../../session/usage.js';
const REFUSED = 'This connection may not read the usage.';
const UNEXPECTED = 'Hatchling answered with something else.';
/** Why limits weren't set, by the broker's refusal. */
const NOT_SET: Readonly<Record<Refusal, string>> = {
    bad_request: 'Hatchling didn’t take those limits: a token limit is a whole number of tokens, from 1 to a quadrillion, and a spend limit is from $0 to a billion dollars.',
    unavailable: 'Hatchling couldn’t keep the limits. It counts usage only when scheduling is on; its log says if a write failed.',
    not_granted: 'This connection may not set the limits.',
    not_connected: 'Not connected.',
};
/** The broker's report, in the app's words. */
export function usageOf(report: UsageReport): Usage {
    return {
        counted: report.counted,
        days: report.days.map(day => ({ date: day.date, calls: day.calls, inputTokens: day.input_tokens, outputTokens: day.output_tokens, unreported: day.unreported, cachedTokens: day.cached_tokens ?? 0, costMicroUsd: day.cost_micro_usd ?? 0 })),
        models: report.models.map(model => ({ model: model.model, calls: model.calls, inputTokens: model.input_tokens, outputTokens: model.output_tokens, cachedTokens: model.cached_tokens ?? 0, costMicroUsd: model.cost_micro_usd ?? 0, unlisted: model.unlisted ?? false })),
        limits: { daily: report.limits.daily_tokens ?? null, monthly: report.limits.monthly_tokens ?? null, dailySpend: report.limits.daily_spend_micro_usd ?? null, monthlySpend: report.limits.monthly_spend_micro_usd ?? null },
        spent: { today: report.spent.today, month: report.spent.month, monthOf: report.spent.month_of, costToday: report.spent.cost_today_micro_usd ?? 0, costMonth: report.spent.cost_month_micro_usd ?? 0 },
        pricesOf: report.prices_of ?? '',
        limitsUnread: report.limits_unread ?? false,
        spentUnread: report.spent_unread ?? false,
    };
}
/** The run answering the owner in one chat. */
interface Running {
    /** What its model has written so far, as the broker counted it (#775). */
    writing: number | null;
    /** Since when it has waited on its model, by the broker's time (#872). */
    waiting: string | null;
    /** What it works on, as the broker names it; none while it works on nothing. */
    doing: string | null;
    /** What it asked the owner, and waits for the answer to. */
    readonly asks: Set<string>;
    /** Since when, by the broker's time, in milliseconds. */
    asked: number;
    /** How long it had waited for the owner before that, in milliseconds: none once that can't be told. */
    askedFor: number | null;
    /** The connection was opened again since it asked: when it went on may never be heard. */
    isUnsure: boolean;
}
/** The broker gives an answer a run waits for a quarter of an hour, and any other a day, or until what's scheduled is due: no longer than this is the first. */
const HELD_MS = 3600000;
/** Whether the run that asked `request` at `ts` waits for the answer. The broker doesn't say it: its deadline does. What it does later, once it's approved, has words of its own for approving, and holds no run up. */
function holdsUp(request: ConfirmationRequest, ts: string): boolean {
    return (request.approve ?? null) === null && Date.parse(request.expires_at ?? '') - Date.parse(ts) <= HELD_MS;
}
/** How long a burst of run summaries is gathered before the composer repaints: a replay's arrive together. */
export const SETTLE_MS = 50;
export class LiveUsage implements UsagePort {
    readonly #client: LiveClient;
    readonly #changed: () => void;
    readonly #nextId: () => string;
    readonly #later: (run: () => void) => void;
    #state: UsageState = { kind: 'unread' };
    /** Each chat's last answer's context, by the app's chat id (WO-056). */
    readonly #contexts = new Map<string, ContextUse>();
    /** Each chat's run, by the app's chat id. */
    readonly #running = new Map<string, Running>();
    #settling = false;
    #ready = false;
    constructor(client: LiveClient, changed: () => void, nextId: () => string, later: (run: () => void) => void = run => { setTimeout(run, SETTLE_MS); }) {
        this.#client = client;
        this.#changed = changed;
        this.#nextId = nextId;
        this.#later = later;
        client.subscribe(() => this.#watch());
    }
    current(): UsageState {
        return this.#state;
    }
    context(chatId: string): ContextUse | null {
        return this.#contexts.get(chatId) ?? null;
    }
    written(chatId: string): number | null {
        return this.#running.get(chatId)?.writing ?? null;
    }
    waitingSince(chatId: string): string | null {
        return this.#running.get(chatId)?.waiting ?? null;
    }
    isAsking(chatId: string): boolean {
        return (this.#running.get(chatId)?.asks.size ?? 0) > 0;
    }
    askedFor(chatId: string): number | null {
        const run = this.#running.get(chatId);
        return run === undefined ? 0 : run.askedFor;
    }
    #run(wire: string | null | undefined): Running {
        const chatId = appChat(wire ?? MAIN_CHAT);
        const run = this.#running.get(chatId) ?? { writing: null, waiting: null, doing: null, asks: new Set<string>(), asked: 0, askedFor: 0, isUnsure: false };
        this.#running.set(chatId, run);
        return run;
    }
    /** The chat `chatId` is gone. */
    forget(chatId: string): void {
        this.#running.delete(chatId);
        this.#contexts.delete(chatId);
    }
    /**
     * A step of the run answering the owner in the chat it names, at `ts` as the broker timed it,
     * with what its model has written so far when the broker said. A step of
     * its model's, and not one loading it or turned away (#1066), starts its wait for the model; the
     * broker says one as each call starts after a tool, and after each reply.
     * While a call's reply streams in, the broker says an estimate as its
     * events come (WO-064): a count of the whole run's, never one to add, so
     * the call's real count replaces it, and each restarts the wait, so a
     * quiet model is one that has sent nothing, not one whose call is long.
     */
    observeStep(step: {
        readonly tool?: string | null;
        readonly tokens?: number | null;
        readonly loading?: string | null;
        readonly estimated?: boolean;
        readonly busy?: boolean;
        readonly chat_id?: string | null;
    }, ts: string | null = null): void {
        const run = this.#run(step.chat_id);
        // It goes on, whether it was answered or waited long enough.
        if (run.asks.size > 0)
            this.#goesOn(run, run.isUnsure ? null : ts);
        // None written, as a count taken back to none says, shows nothing.
        if (typeof step.tokens === 'number')
            run.writing = step.tokens > 0 ? step.tokens : null;
        run.waiting = (step.tool ?? null) === null && (step.loading ?? null) === null && step.busy !== true ? ts : null;
    }
    /**
     * The agent asks the owner something, at `ts` as the broker timed it. A run that's at its
     * model waits for no answer: then it's another that asks, as a scheduled
     * one, whose questions are the main chat's.
     */
    observeAsked(request: ConfirmationRequest, ts: string): void {
        const run = this.#run(request.chat_id);
        if (run.waiting !== null || !holdsUp(request, ts))
            return;
        if (run.asks.size === 0) {
            run.asked = Date.parse(ts);
            run.isUnsure = false;
        }
        run.asks.add(request.confirmation_id);
    }
    /** What it asked was answered at `ts`, or can't be any more: the run that waited for it goes on. */
    observeAnswered(confirmationId: string, ts: string): void {
        for (const run of this.#running.values())
            if (run.asks.delete(confirmationId) && run.asks.size === 0)
                this.#goesOn(run, ts);
    }
    /** `run` waits for the owner no more, since `ts` where that's known. */
    #goesOn(run: Running, ts: string | null): void {
        const waited = Date.parse(ts ?? '') - run.asked;
        run.asks.clear();
        run.askedFor = run.askedFor === null || Number.isNaN(waited) ? null : run.askedFor + Math.max(waited, 0);
    }
    /**
     * A run's record: a chat answer's model calls say how full the context got,
     * in the chat it answered (WO-056). A record from before it named its chat
     * is the main chat's. A burst of them, as a replay brings, repaints once,
     * when it settles: the composer never flickers through older answers.
     */
    observeRun(event: ActivityEvent): void {
        if (event.event !== 'run_summary' || !event.chat || event.model_calls === 0)
            return;
        const parts = event.context_parts ?? null;
        const chat = event.chat_id ?? null;
        this.#contexts.set(chat === null ? MAIN_CHAT : appChat(chat), {
            tokens: event.peak_input_tokens,
            window: event.context_window ?? null,
            onCpu: event.model_on_cpu ?? null,
            memoryLow: event.memory_low ?? false,
            model: event.model ?? null,
            parts: parts === null ? null : { system: parts.system, tools: parts.tools, memory: parts.memory, conversation: parts.conversation },
        });
        if (this.#settling)
            return;
        this.#settling = true;
        this.#later(() => {
            this.#settling = false;
            this.#changed();
        });
    }
    /** The agent began on something else, or is done: what the run before wrote and waited for is past. No reply says so, as any may be a scheduled run's (#1415). */
    observeStatus(state: AgentState, detail: string, wire: string | null = null): void {
        const run = this.#run(wire);
        const doing = state === 'idle' ? null : state === 'working' ? detail : run.doing;
        if (doing !== null && doing === run.doing)
            return;
        run.doing = doing;
        run.writing = null;
        run.waiting = null;
        run.asks.clear();
        run.askedFor = 0;
    }
    /** An answer from the agent, or Hatchling's own word, came after model calls: read again. */
    observe(message: ChatMessage): void {
        if (message.author === 'user')
            return;
        void this.refresh();
    }
    async refresh(): Promise<void> {
        const reply = await this.#client.request(this.#nextId(), { action: 'read_usage' });
        if (reply.kind !== 'answered')
            this.#state = { kind: 'failed', detail: reply.detail };
        else if (reply.result.result === 'usage')
            this.#state = { kind: 'read', usage: usageOf(reply.result.usage) };
        else
            this.#state = reply.result.result === 'refused' ? { kind: 'failed', detail: REFUSED, refused: refusalOf(reply.result.reason) } : { kind: 'failed', detail: UNEXPECTED };
        this.#changed();
    }
    async setLimits(limits: UsageLimits): Promise<CommandResult> {
        const reply = await this.#client.request(this.#nextId(), {
            action: 'set_usage_limits',
            limits: {
                ...(limits.daily === null ? {} : { daily_tokens: limits.daily }),
                ...(limits.monthly === null ? {} : { monthly_tokens: limits.monthly }),
                ...(limits.dailySpend === null ? {} : { daily_spend_micro_usd: limits.dailySpend }),
                ...(limits.monthlySpend === null ? {} : { monthly_spend_micro_usd: limits.monthlySpend }),
            },
        });
        if (reply.kind !== 'answered')
            return { ok: false, message: reply.detail };
        if (reply.result.result === 'refused')
            return { ok: false, message: NOT_SET[reply.result.reason] };
        if (reply.result.result !== 'usage')
            return { ok: false, message: UNEXPECTED };
        this.#state = { kind: 'read', usage: usageOf(reply.result.usage) };
        this.#changed();
        const none = Object.values(limits).every(limit => limit === null);
        return { ok: true, message: none ? 'No limits now.' : 'Limits saved. Hatchling checks them before every model call.' };
    }
    /** Read it each time the connection opens. */
    #watch(): void {
        const ready = this.#client.connection().kind === 'ready';
        if (ready && !this.#ready) {
            for (const run of this.#running.values())
                run.isUnsure = true;
            void this.refresh();
        }
        this.#ready = ready;
    }
}
