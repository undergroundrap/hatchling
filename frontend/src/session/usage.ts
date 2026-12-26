// The model usage the broker counted, as the model server reported it with each
// reply, and the limits the owner set on it: what the owner's Settings shows in
// place of a plan's quota. The counts are read, never written: nothing the app
// does changes what was counted. The limits are the owner's to set, and the
// broker enforces them before every model call.
import type { ReadRefusal } from './refusal.js';
import type { CommandResult } from '../protocol/models.js';
export interface UsageDay {
    /** `YYYY-MM-DD` on the machine's clock. */
    readonly date: string;
    readonly calls: number;
    /** Tokens the model read: prompts, history and tool results. */
    readonly inputTokens: number;
    /** Tokens the model wrote, thinking included. */
    readonly outputTokens: number;
    /** Calls whose reply reported no usage, so their tokens aren't counted. */
    readonly unreported: number;
    /** Of the tokens read, those the model's server said it read from its cache (#814). */
    readonly cachedTokens: number;
    /** What its calls to providers that charge cost, in millionths of a dollar (WO-066). */
    readonly costMicroUsd: number;
}
export interface UsageModel {
    readonly model: string;
    readonly calls: number;
    readonly inputTokens: number;
    readonly outputTokens: number;
    /** Of the tokens read, those its server said it read from its cache. */
    readonly cachedTokens: number;
    /** What its calls cost, in millionths of a dollar. */
    readonly costMicroUsd: number;
    /** Whether a call was counted at its provider's dearest price, for want of the model's own. */
    readonly unlisted: boolean;
}
/** The most tokens, and the most spent on paid model calls, the owner allows, read and written together: `null` is no limit. */
export interface UsageLimits {
    /** Tokens in a day, on the machine's clock. */
    readonly daily: number | null;
    /** Tokens in a calendar month. */
    readonly monthly: number | null;
    /** What paid calls may cost in a day, in millionths of a dollar (WO-066): 0 allows none. */
    readonly dailySpend: number | null;
    /** What paid calls may cost in a calendar month, in millionths of a dollar: 0 allows none. */
    readonly monthlySpend: number | null;
}
/** The tokens, and the cost of paid calls, counted toward the limits. */
export interface UsageSpent {
    readonly today: number;
    readonly month: number;
    /** The month, `YYYY-MM`. */
    readonly monthOf: string;
    /** What paid calls cost today, in millionths of a dollar. */
    readonly costToday: number;
    /** What paid calls cost this month, in millionths of a dollar. */
    readonly costMonth: number;
}
export interface Usage {
    /** Whether the broker counts usage at all. */
    readonly counted: boolean;
    /** The last seven days, today first. */
    readonly days: readonly UsageDay[];
    /** Each model over those days, the most tokens first. */
    readonly models: readonly UsageModel[];
    readonly limits: UsageLimits;
    readonly spent: UsageSpent;
    /** When the prices costs are counted at were read, `YYYY-MM-DD`; empty from a broker that counts none. */
    readonly pricesOf: string;
    /** Whether the limits are there and couldn't be read (#1022): `limits` is then none, and Hatchling holds back every model call. */
    readonly limitsUnread: boolean;
    /** Whether what's been counted this month couldn't all be read: `spent` is then nothing, and the calls a limit needs it for are held back. */
    readonly spentUnread: boolean;
}
/** What filled a prompt (WO-056): the broker's split of the model server's count, by size. */
export interface ContextParts {
    readonly system: number;
    readonly tools: number;
    readonly memory: number;
    readonly conversation: number;
}
/** How full the model's context was on the chat's last answer, as the broker counted it. */
export interface ContextUse {
    /** Tokens the largest model call of that answer read. */
    readonly tokens: number;
    /** The model's context window: as its server says, or as the operator declared it. */
    readonly window: number | null;
    /** Bytes of the model that ran on the CPU on that answer, as its server says: answers are slower. */
    readonly onCpu: number | null;
    /** Whether the computer was low on memory on that answer. */
    readonly memoryLow: boolean;
    /** The model that answered, as Hatchling's settings name it (WO-056); `null` when they don't. */
    readonly model: string | null;
    /** What filled that answer's largest prompt (WO-056); `null` when the broker didn't say. */
    readonly parts: ContextParts | null;
}
/** Usage as last read: not yet, couldn't be, or what the broker said. */
export type UsageState = {
    readonly kind: 'unread';
} | {
    readonly kind: 'failed';
    readonly detail: string;
    /** Set when Hatchling answered, and refused. */
    readonly refused?: ReadRefusal;
} | {
    readonly kind: 'read';
    readonly usage: Usage;
};
export interface UsagePort {
    current(): UsageState;
    /** Read it again from the broker. */
    refresh(): Promise<void>;
    /** Set the limits, each replacing what was set. */
    setLimits(limits: UsageLimits): Promise<CommandResult>;
    /** How full the context was on chat `chatId`'s last answer: none until one is recorded there. */
    context(chatId: string): ContextUse | null;
    /** The tokens the model has written so far for the run working in chat `chatId`, as the broker counted them (#775): none before its first reply. */
    written(chatId: string): number | null;
    /**
     * Since when the run working in chat `chatId` has waited on its model's
     * reply, as the broker timed its last word (#872): while that word was
     * that the model is at work, and not that it's loading. None otherwise.
     */
    waitingSince(chatId: string): string | null;
    /** Whether the run working in chat `chatId` waits for the owner to answer what it asked. */
    isAsking(chatId: string): boolean;
    /** How long that run had waited for the owner's answers before, in milliseconds, by the broker's times: none where the app can't tell. */
    askedFor(chatId: string): number | null;
}
