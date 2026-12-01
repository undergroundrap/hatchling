// What a run's model saw and said (WO-060), read from the broker's sealed trace
// through the owner's `manage_runs`: the run found by its cell, its calls a
// page at a time, and each call's request and reply in parts, as forwarded.
// Read only when the owner asks, in the run's evidence: a trace can be many
// calls, and nothing in it is needed until then.
//
// Each turn shows what its request sent that the one before didn't, so a
// long run reads as what happened, not the same system prompt and history
// again and again. The model's own earlier replies are left out of what was
// sent: they are the turns before it.
import type { ModelMessage, ModelToolCall, ModelTrace, ModelTurn, RunsPort } from '../../session/runs.js';
import type { LiveClient } from './client.js';
import type { CallSide, RunsOp, RunsResult, TracedCall } from './protocol/generated.js';
const UNREAD: ModelTrace = { kind: 'unread' };
const REFUSED = 'This connection may not read what the model saw.';
const UNEXPECTED = 'Hatchling answered with something else, so nothing is shown. Try again.';
const OFF = 'Hatchling keeps no traces here: tracing or scheduled work is off.';
const FAILED = 'Hatchling couldn’t read its traces. `hatchling-broker doctor`, run as root, checks the install.';
const NONE = 'Hatchling kept no trace of this run. It keeps the last 7 days or 200 runs, and a new conversation forgets the runs before it.';
const GONE = 'This run’s trace is no longer kept.';
const FINDING = 'Finding the run’s trace…';
const REQUEST_UNREAD = 'What this call sent couldn’t be read.';
const REPLY_UNREAD = 'What the model answered couldn’t be read.';
/** A body as read: its bytes, not kept, not readable, or the read failed. */
type Body = {
    readonly kind: 'bytes';
    readonly bytes: Uint8Array;
} | {
    readonly kind: 'missing';
} | {
    readonly kind: 'unreadable';
} | {
    readonly kind: 'failed';
    readonly detail: string;
};
/** `data` as bytes; none when it isn't base64. */
export function decoded(data: string): Uint8Array | null {
    try {
        return Uint8Array.from(atob(data), char => char.charCodeAt(0));
    }
    catch {
        return null;
    }
}
/** `bytes` as JSON; `undefined` when they aren't UTF-8 JSON. */
export function parsed(bytes: Uint8Array): unknown {
    try {
        return JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes));
    }
    catch {
        return undefined;
    }
}
function isRecord(value: unknown): value is Record<string, unknown> {
    return typeof value === 'object' && value !== null && !Array.isArray(value);
}
/** A message's words: its text, or each part's, or the content as written. */
export function textOf(content: unknown): string {
    if (typeof content === 'string')
        return content;
    if (content === null || content === undefined)
        return '';
    if (Array.isArray(content))
        return content.map(part => isRecord(part) && typeof part['text'] === 'string' ? part['text'] : JSON.stringify(part)).join('\n');
    return JSON.stringify(content);
}
/** A request's messages. */
function messagesOf(request: unknown): readonly unknown[] {
    return isRecord(request) && Array.isArray(request['messages']) ? request['messages'] : [];
}
function roleOf(message: unknown): string {
    return isRecord(message) && typeof message['role'] === 'string' ? message['role'] : 'unknown';
}
/** What `now` sent that `before` didn't: past what they share from the start, the model's own replies left out. */
export function newSince(before: readonly unknown[], now: readonly unknown[]): readonly ModelMessage[] {
    let shared = 0;
    while (shared < before.length && shared < now.length && JSON.stringify(before[shared]) === JSON.stringify(now[shared]))
        shared += 1;
    return now.slice(shared)
        .filter(message => roleOf(message) !== 'assistant')
        .map(message => ({ role: roleOf(message), text: textOf(isRecord(message) ? message['content'] : message) }));
}
/** What the model thought, answered and asked for, from its reply. */
export function replyOf(reply: unknown): Pick<ModelTurn, 'thinking' | 'answer' | 'toolCalls'> {
    const choices = isRecord(reply) && Array.isArray(reply['choices']) ? reply['choices'] : [];
    const first: unknown = choices[0];
    const message = isRecord(first) && isRecord(first['message']) ? first['message'] : {};
    const thinking = [message['reasoning'], message['reasoning_content']].find(field => typeof field === 'string');
    const calls = Array.isArray(message['tool_calls']) ? message['tool_calls'] : [];
    return {
        thinking: typeof thinking === 'string' ? thinking : '',
        answer: textOf(message['content']),
        toolCalls: calls.map((call): ModelToolCall => {
            const named = isRecord(call) && isRecord(call['function']) ? call['function'] : {};
            const args = named['arguments'];
            return {
                name: typeof named['name'] === 'string' ? named['name'] : 'unnamed',
                arguments: typeof args === 'string' ? args : JSON.stringify(args ?? {}),
            };
        }),
    };
}
/** How a call ended, in the page's words. */
export function outcomeOf(status: number | null | undefined): string {
    if (status === null || status === undefined)
        return 'No reply came';
    return status >= 200 && status < 300 ? 'Answered' : `Failed: the model’s server answered ${status}`;
}
/** `chunks` as one run of bytes. */
function joined(chunks: readonly Uint8Array[]): Uint8Array {
    const whole = new Uint8Array(chunks.reduce((total, chunk) => total + chunk.length, 0));
    let at = 0;
    for (const chunk of chunks) {
        whole.set(chunk, at);
        at += chunk.length;
    }
    return whole;
}
export class LiveRuns implements RunsPort {
    readonly #client: LiveClient;
    readonly #cellOf: (threadId: string) => string | undefined;
    readonly #changed: () => void;
    readonly #nextId: () => string;
    readonly #traces = new Map<string, ModelTrace>();
    constructor(client: LiveClient, cellOf: (threadId: string) => string | undefined, changed: () => void, nextId: () => string) {
        this.#client = client;
        this.#cellOf = cellOf;
        this.#changed = changed;
        this.#nextId = nextId;
    }
    has(threadId: string): boolean {
        return this.#cellOf(threadId) !== undefined;
    }
    current(threadId: string): ModelTrace {
        return this.#traces.get(threadId) ?? UNREAD;
    }
    load(threadId: string): void {
        const cell = this.#cellOf(threadId);
        if (cell === undefined || this.current(threadId).kind === 'loading')
            return;
        void this.read(threadId, cell);
    }
    /** Read `cell`'s trace as the thread `threadId`'s. */
    async read(threadId: string, cell: string): Promise<void> {
        this.#set(threadId, { kind: 'loading', progress: FINDING });
        this.#set(threadId, await this.#trace(threadId, cell));
    }
    #set(threadId: string, trace: ModelTrace): void {
        this.#traces.set(threadId, trace);
        this.#changed();
    }
    async #trace(threadId: string, cell: string): Promise<ModelTrace> {
        const listed = await this.#ask({ op: 'list' });
        if (typeof listed === 'string')
            return { kind: 'failed', detail: listed };
        if (listed.result !== 'listed')
            return this.#ended(listed);
        const run = listed.runs.find(item => item.run.startsWith(`${cell}@`));
        if (run === undefined)
            return { kind: 'none', detail: NONE };
        const calls: TracedCall[] = [];
        let from: number | null = 0;
        while (from !== null) {
            const page = await this.#ask({ op: 'trace', run: run.run, from });
            if (typeof page === 'string')
                return { kind: 'failed', detail: page };
            if (page.result !== 'trace')
                return this.#ended(page);
            calls.push(...page.calls);
            from = page.next ?? null;
        }
        const turns: ModelTurn[] = [];
        let before: readonly unknown[] = [];
        for (const call of calls) {
            this.#set(threadId, { kind: 'loading', progress: `Reading turn ${call.position + 1} of ${calls.length}…` });
            const turn = await this.#turn(run.run, call, before);
            if (typeof turn === 'string')
                return { kind: 'failed', detail: turn };
            turns.push(turn.turn);
            before = turn.messages ?? before;
        }
        return { kind: 'read', turns };
    }
    /** One call as a turn, and its request's messages when they were read; a sentence when the read failed. */
    async #turn(run: string, call: TracedCall, before: readonly unknown[]): Promise<{
        readonly turn: ModelTurn;
        readonly messages: readonly unknown[] | null;
    } | string> {
        const base = { number: call.position + 1, outcome: outcomeOf(call.status), seconds: Math.max(0, call.ended - call.started), kept: call.kept };
        const empty = { sent: [], tools: 0, thinking: '', answer: '', toolCalls: [], unread: '' };
        if (!call.kept)
            return { turn: { ...base, ...empty }, messages: null };
        const request = await this.#body(run, call.position, 'request');
        if (request.kind === 'failed')
            return request.detail;
        const reply = await this.#body(run, call.position, 'reply');
        if (reply.kind === 'failed')
            return reply.detail;
        const asked = request.kind === 'bytes' ? parsed(request.bytes) : undefined;
        const answered = reply.kind === 'bytes' ? parsed(reply.bytes) : undefined;
        const unread = [
            request.kind !== 'missing' && asked === undefined ? REQUEST_UNREAD : '',
            reply.kind !== 'missing' && answered === undefined ? REPLY_UNREAD : '',
        ].filter(Boolean).join(' ');
        const messages = asked === undefined ? null : messagesOf(asked);
        const tools = isRecord(asked) && Array.isArray(asked['tools']) ? asked['tools'].length : 0;
        return {
            turn: { ...base, ...empty, ...replyOf(answered), sent: messages === null ? [] : newSince(before, messages), tools, unread },
            messages,
        };
    }
    /** A call's `side`, read whole from its parts. */
    async #body(run: string, position: number, side: CallSide): Promise<Body> {
        const chunks: Uint8Array[] = [];
        // How many parts the body is, as the first part says: at least the first is asked.
        let parts = 1;
        for (let part = 0; part < parts; part += 1) {
            const answer = await this.#ask({ op: 'call', run, position, side, part });
            if (typeof answer === 'string')
                return { kind: 'failed', detail: answer };
            if (answer.result === 'not_kept' || answer.result === 'not_found')
                return { kind: 'missing' };
            if (answer.result !== 'part')
                return { kind: 'failed', detail: this.#says(answer) };
            const bytes = decoded(answer.data);
            if (bytes === null)
                return { kind: 'unreadable' };
            chunks.push(bytes);
            parts = answer.parts;
        }
        return { kind: 'bytes', bytes: joined(chunks) };
    }
    /** What a trace ended with: kept by none, or a failure. */
    #ended(outcome: RunsResult): ModelTrace {
        if (outcome.result === 'not_found')
            return { kind: 'none', detail: GONE };
        if (outcome.result === 'off')
            return { kind: 'none', detail: OFF };
        return { kind: 'failed', detail: this.#says(outcome) };
    }
    #says(outcome: RunsResult): string {
        return outcome.result === 'failed' ? FAILED : outcome.result === 'off' ? OFF : UNEXPECTED;
    }
    /** The broker's answer to `op`, or a sentence when there was none. */
    async #ask(op: RunsOp): Promise<RunsResult | string> {
        const reply = await this.#client.request(this.#nextId(), { action: 'manage_runs', op });
        if (reply.kind !== 'answered')
            return reply.detail;
        if (reply.result.result === 'refused')
            return REFUSED;
        return reply.result.result === 'runs' ? reply.result.outcome : UNEXPECTED;
    }
}
