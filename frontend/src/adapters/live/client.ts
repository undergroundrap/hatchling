// The live adapter's connection to the broker, over a transport the
// host supplies. It speaks the frontend protocol: `hello`, then
// `subscribe` from the last event applied, then events and action results.
// Every frame is checked against the schema before it is read; one that does
// not conform ends the connection loudly instead of being skipped, because a
// skipped event would be lost for good.
import type { ConnectionState } from '../../session/chat-session.js';
import { fitsIn, MOST_FRAME } from '../../session/limits.js';
import { HatchlingClock } from './clock.js';
import { decodeResponse, encodeRequest } from './protocol/decode.js';
import type { ActionRefusal, Decision, ScheduleGrant, UiAction, UiActionResult, UiEvent, UiResponse } from './protocol/generated.js';
import { EventLedger } from './protocol/reconcile.js';
import { wholeAnswer } from './protocol/parts.js';
import type { Standing } from './protocol/reconcile.js';
import { hello, readHandshake } from './protocol/version.js';
import { STARTS, silence } from './starts.js';
/** What the transport reports. A connection ends with exactly one `closed`. */
export interface TransportHandlers {
    opened(): void;
    received(text: string): void;
    closed(detail: string): void;
}
/**
 * One ordered, reliable, message-framed duplex channel ( transport).
 * `send` never throws: a frame that cannot be sent ends the connection.
 */
export interface UiTransport {
    connect(handlers: TransportHandlers): void;
    send(text: string): void;
    close(): void;
    /** Calls `run` after `ms` unless the returned cancel comes first: the clock the app's waits on Hatchling are timed by. */
    wait(run: () => void, ms: number): () => void;
}
/** What the broker says of this connection's call (WO-049). */
export type CallFrame = Extract<UiResponse, {
    type: 'call';
}>;
/**
 * Why Hatchling refused an action. An answer too long to send is a `Reply` of
 * `unknown` instead, and one a side chat can't take (WO-078, WO-082) is `unsent`, with
 * why in words: nothing was done, whatever it was.
 */
export type Refusal = Exclude<ActionRefusal, 'too_big' | 'no_such_chat' | 'main_chat_only' | 'chat_shares'>;
/** What Hatchling answered an action with. */
export type Answer = Exclude<UiActionResult, {
    readonly result: 'refused';
}> | {
    readonly result: 'refused';
    readonly reason: Refusal;
};
/** What became of an action: answered, never sent, or sent with no answer. */
export type Reply = {
    readonly kind: 'answered';
    readonly result: Answer;
} | {
    readonly kind: 'unsent';
    readonly detail: string;
    /** The app held it back, for what `detail` says: till the owner's word on a file, or for a choice of a model that wasn't taken. */
    readonly held?: 'file' | 'choice';
    /** It was sent as in a separate chat, and the chat shares now (WO-082). */
    readonly isShared?: true;
} | {
    readonly kind: 'unknown';
    readonly detail: string;
    /** The answer was too long to send. */
    readonly tooLong?: true;
};
const CONNECTING: ConnectionState = { kind: 'reconnecting', detail: 'Connecting to Hatchling…' };
/**
 * How long a connection may wait for Hatchling's welcome before the app closes
 * it and tries again: seconds, not minutes (#844). Longer than the broker
 * waits for the app's hello.
 */
export const GREETING_MS = 15000;
/**
 * How long after its welcome what Hatchling kept is taken to be all in, in
 * milliseconds, though the newest it named hasn't come: one it let go of just
 * then never does.
 */
export const LATE_MS = 8000;
/** Tried again, saying which step didn't come: the connection opening, or Hatchling's answer. */
const NOT_OPENED: ConnectionState = { kind: 'reconnecting', detail: 'The connection to Hatchling didn’t open, so the app is trying again.' };
const NOT_ANSWERED: ConnectionState = { kind: 'reconnecting', detail: 'Hatchling didn’t answer the app, so it’s trying again.' };
/** What's said beside why a connection ended that had been welcomed, while the first try again is on its way. */
const TRIES = 'The app is trying again.';
/** A try again that never opened: the network is away, or nothing answers there yet. */
const STILL_AWAY: ConnectionState = { kind: 'offline', detail: 'The connection to Hatchling didn’t open. The app keeps trying. If Hatchling isn’t running, open it from the Start menu, or on Linux start it: `sudo systemctl start hatchling`.' };
const LONGEST_PAUSE_MS = 30000;
/**
 * How long the app waits before each try again, in milliseconds, once a
 * connection it was welcomed on has ended (#1497). After these it goes on by
 * the last, but only while none opens. One that opens and ends without a
 * welcome is mostly an address whose key no longer works, which no try mends:
 * as many of those in a row as there are pauses, as Hatchling may still be
 * starting, and it's tried no more.
 */
export const PAUSES_MS: readonly number[] = [1000, 2000, 5000, 10000, LONGEST_PAUSE_MS];
/** How long a connection has to stand after its welcome before the pauses begin anew, in milliseconds: one that ends right after each welcome isn't tried every second for good. */
export const STOOD_MS = 60000;
const READY: ConnectionState = { kind: 'ready', detail: '' };
/**
 * A connection that opens and ends before Hatchling's welcome: the broker closes
 * one whose key it doesn't take without a word, as after a restart, which mints a
 * new key; the host closes one when the broker isn't running.
 */
const NOT_LET_IN = 'Hatchling didn’t let the app in. If it restarted, this address’s key no longer works: run `hatchling-host url` and open the address it prints, or on Windows, open Hatchling from the Start menu. If it isn’t running on Linux, start it: `sudo systemctl start hatchling`.';
const UNREADABLE = 'Hatchling sent a message this version of the app cannot read, so the app disconnected rather than miss it. Reload the app, or restart the broker, so both are the same version.';
const REPEATED = 'Hatchling repeated its handshake in the middle of the session, so the app disconnected.';
const TOO_BIG = 'Hatchling’s answer was too long to send here. If you asked it to change something, it may have: check before you try again.';
const UNANSWERED = 'The connection closed before Hatchling answered. It may still have been received.';
const NOT_CONNECTED = 'The app is not connected to Hatchling, so nothing was sent.';
const TOO_LONG = 'This is too long to send to Hatchling at once, so nothing was sent. Make it shorter and try again.';
const NOT_CHOSEN = 'Nothing was started, as your change of model wasn’t confirmed. Check the model, then try again.';
const LOCKED = 'In a terminal on this machine, run: sudo hatchling-broker unlock. Then, as yourself, run: hatchling-host url, and open the address it gives. On Windows, open Hatchling from the Start menu.';
/** What the owner is told of an action for a side chat that was deleted, and of one only the main chat takes (WO-078). */
const NO_SUCH_CHAT = 'This chat was deleted, so nothing was done.';
const MAIN_CHAT_ONLY = 'Only the main chat can do this, so nothing was done. Open it and try again there.';
const CHAT_SHARES = 'This chat shares its memory now, so nothing was sent.';
/** `result`, as the app reads it: an answer too long to send says nothing of whether it was done (#863). */
function reply(result: UiActionResult): Reply {
    if (result.result !== 'refused')
        return { kind: 'answered', result };
    if (result.reason === 'too_big')
        return { kind: 'unknown', detail: TOO_BIG, tooLong: true };
    if (result.reason === 'chat_shares')
        return { kind: 'unsent', detail: CHAT_SHARES, isShared: true };
    if (result.reason === 'no_such_chat' || result.reason === 'main_chat_only')
        return { kind: 'unsent', detail: result.reason === 'no_such_chat' ? NO_SUCH_CHAT : MAIN_CHAT_ONLY };
    return { kind: 'answered', result: { result: 'refused', reason: result.reason } };
}
/** What waits for a choice of a model to be settled, as it was asked for. */
interface Waiting {
    readonly requestId: string;
    readonly action: UiAction;
    readonly answer: (reply: Reply) => void;
}
/** What Hatchling's host says of the vault: nothing, on a page it didn't serve. */
export type HostState = 'locked' | 'unlocked' | 'no-host';
/** The answer to `ask`. Anything but the host's own answer means no host. */
export async function hostState(ask: () => Promise<{
    json(): Promise<unknown>;
}>): Promise<HostState> {
    try {
        const said = await (await ask()).json();
        if (typeof said !== 'object' || said === null || !('locked' in said) || typeof said.locked !== 'boolean')
            return 'no-host';
        return said.locked ? 'locked' : 'unlocked';
    }
    catch {
        return 'no-host';
    }
}
/** Asks the host that served this page, if one did. */
export function askTheHost(): Promise<HostState> {
    return hostState(() => fetch('/hatchling-locked'));
}
export class LiveClient {
    readonly #transport: UiTransport;
    readonly #name: string;
    readonly #token: string | undefined;
    readonly #sink: (event: UiEvent) => string | undefined;
    readonly #locked: () => Promise<boolean>;
    readonly #ledger = new EventLedger();
    readonly #listeners = new Set<() => void>();
    readonly #replies = new Map<string, Promise<Reply>>();
    readonly #settlers = new Map<string, (reply: Reply) => void>();
    /** While a choice of a model is on its way, what waits for it, in the order it was asked for; else null. */
    #choice: Waiting[] | null = null;
    /** What has come of each answer too long for one frame. */
    readonly #parts = new Map<string, UiActionResult[]>();
    #phase: 'idle' | 'greeting' | 'open' | 'ended' = 'idle';
    #generation = 0;
    /** Stops the bound on a greeting: called once it's welcomed or ended. */
    #greeting: () => void = () => undefined;
    /** Stops the wait before the next try again. */
    #again: () => void = () => undefined;
    /** How often it was tried again since a connection last stood: null before the first welcome, when only the owner has it tried again. */
    #tries: number | null = null;
    /** How many of them opened, and ended without a welcome, one after the other. */
    #refused = 0;
    /** Ends the wait for the connection to have stood a while. */
    #stood: () => void = () => { };
    #connection: ConnectionState = CONNECTING;
    /** Told what the broker says of this connection's call: none of it is an event. */
    #calls: (frame: CallFrame) => void = () => undefined;
    /** Told of each action Hatchling answered, before who asked is. */
    #answered: (action: UiAction, result: Answer) => void = () => undefined;
    /** What the events' times say of Hatchling's own clock. */
    readonly #clock = new HatchlingClock();
    /** Whether what the broker kept is all in, on this connection. */
    #isCaughtUp = false;
    /** Stops the bound on the wait for it. */
    #late: () => void = () => undefined;
    /** Why the agent may not be started now, or given what's said in a call (`isSound`): empty when it may. */
    #guard: (chatId: string | null, isSound: boolean) => string = () => '';
    /** What this connection holds, as the broker's welcome named it. */
    #grants: readonly ScheduleGrant[] = [];
    /** The newest event the broker's stream still kept for this app as it was last welcomed: none, where it named none. One after it comes as it happens. Not welcomed yet, any there may be. */
    #keptTo = Infinity;
    /**
     * `sink` receives each event once, in order, before listeners hear of it.
     * It returns a sentence, having changed nothing, when an event breaks the
 * protocol's rules (control moved by a handoff the table does not
     * allow). That ends the connection, and the event is not counted as
     * applied, so a reconnect does not skip past it.
     */
    constructor(transport: UiTransport, name: string, sink: (event: UiEvent) => string | undefined, token?: string, locked: () => Promise<boolean> = () => Promise.resolve(false)) {
        this.#transport = transport;
        this.#name = name;
        this.#sink = sink;
        this.#token = token;
        this.#locked = locked;
    }
    /** `told` hears what the broker says of this connection's call. */
    onCall(told: (frame: CallFrame) => void): void {
        this.#calls = told;
    }
    /** `told` hears of each action Hatchling answered, and with what, before who asked does. */
    onAnswered(told: (action: UiAction, result: Answer) => void): void {
        this.#answered = told;
    }
    connection(): ConnectionState {
        return this.#connection;
    }
    /** The grants this connection holds: none until the broker welcomes it, or from a broker too old to say. */
    grants(): readonly ScheduleGrant[] {
        return this.#grants;
    }
    /** Whether the app has every event the broker's stream still kept for it when it was last welcomed: not before its first welcome. */
    hasKept(): boolean {
        return (this.#ledger.afterSeq() ?? -1) >= this.#keptTo;
    }
    subscribe(listener: () => void): () => void {
        this.#listeners.add(listener);
        return () => { this.#listeners.delete(listener); };
    }
    /**
     * Connect, or reconnect after a close. A connection that's open is kept;
     * one still waiting for its welcome is closed and tried again, as the owner
     * asked to.
     */
    connect(): void {
        if (this.#phase === 'open' || this.#phase === 'ended')
            return;
        if (this.#phase === 'greeting')
            this.#abandon();
        this.#again();
        // The owner asked: from the start again.
        if (this.#tries !== null)
            this.#tries = 0;
        this.#refused = 0;
        this.#greet(CONNECTING);
    }
    #greet(connection: ConnectionState): void {
        const generation = ++this.#generation;
        const current = (): boolean => generation === this.#generation;
        this.#phase = 'greeting';
        this.#update(connection);
        let opened = false;
        this.#greeting = this.#transport.wait(() => {
            this.#abandon();
            this.#greet(opened ? NOT_ANSWERED : NOT_OPENED);
        }, GREETING_MS);
        this.#transport.connect({
            opened: () => {
                opened = true;
                if (current())
                    this.#transport.send(encodeRequest(hello(this.#name, undefined, this.#token)));
            },
            received: text => {
                if (current())
                    this.#receive(text);
            },
            closed: detail => {
                if (!current())
                    return;
                this.#ended(detail, opened);
                const lost = this.#generation;
                void this.#locked().then((locked) => {
                    if (!locked || lost !== this.#generation)
                        return;
                    // Unlocking it starts it anew, with another key.
                    this.#again();
                    this.#update({ kind: 'locked', detail: LOCKED });
                });
            },
        });
    }
    /** The other side ended the connection: `opened`, whether it had opened. Tried again by itself, once the app was in. */
    #ended(detail: string, opened: boolean): void {
        const wasIn = this.#phase === 'open';
        const isTurnedAway = !wasIn && opened;
        this.#refused = isTurnedAway ? this.#refused + 1 : 0;
        const tries = this.#tries;
        if (tries === null || this.#refused >= PAUSES_MS.length) {
            this.#lost({ kind: 'offline', detail: isTurnedAway ? NOT_LET_IN : detail }, 'idle');
            return;
        }
        this.#lost(wasIn ? { kind: 'reconnecting', detail: `${detail} ${TRIES}` } : isTurnedAway ? { kind: 'offline', detail: NOT_LET_IN } : STILL_AWAY, 'idle');
        this.#tries = tries + 1;
        const [pause = LONGEST_PAUSE_MS] = PAUSES_MS.slice(tries);
        // What the owner reads stays while it tries: it changes with what comes of it.
        this.#again = this.#transport.wait(() => { this.#greet(this.#connection); }, pause);
    }
    /** Ask again for every event after the last one applied. Never resends an action. */
    resync(): void {
        if (this.#phase === 'open')
            this.#follow(this.#ledger.afterSeq());
    }
    #follow(after: number | null): void {
        this.#transport.send(encodeRequest({ type: 'subscribe', after_seq: after }));
    }
    /** What's known of a request that waits: without a connection, no more than that it was held. */
    standing(confirmationId: string): Standing | undefined {
        const standing = this.#ledger.standing(confirmationId);
        return standing === 'held' && this.#phase !== 'open' ? 'unsure' : standing;
    }
    /** Whether this connection has said all that the broker kept: the newest it named as it welcomed the app has come, or is waited for no more. Some of it may then still come. */
    caughtUp(): boolean {
        return this.#isCaughtUp;
    }
    /**
     * The time by the newest event's clock and the time since it came, in
     * milliseconds. That event may be wrong, so nothing that may still wait is
     * taken off the page by this alone. It goes on while the connection is lost.
     */
    clock(): number {
        return this.#clock.clock(performance.now());
    }
    /**
     * What time it is by Hatchling's clock, in milliseconds: none where that isn't
     * known, as until something happens there while the app is connected. `clock()`
     * is never later than that, but may be long before it.
     */
    time(): number | null {
        return this.#clock.time({ page: performance.now(), device: Date.now() });
    }
    /** Runs `run` after `ms`, unless what's returned is called first. */
    wait(run: () => void, ms: number): () => void {
        return this.#transport.wait(run, ms);
    }
    /** The decision the broker recorded for a confirmation, if it has. */
    decision(confirmationId: string): Decision | undefined {
        return this.#ledger.decision(confirmationId);
    }
    /** The action deciding a pending confirmation at its current revision, if it is pending. */
    decide(confirmationId: string, decision: Decision, keep?: readonly number[]): UiAction | undefined {
        return this.#ledger.decide(confirmationId, decision, keep);
    }
    /** Has `ask` say why nothing may start the agent in a chat now, or give it what's said in a call, whose chat isn't named: every action that would is asked about (`starts.ts`), and only here. */
    guard(ask: (chatId: string | null, isSound: boolean) => string): void {
        this.#guard = ask;
    }
    /** Why `action` is held back now, if it is: it would start the agent, which the app has a reason not to do yet. */
    held(action: UiAction): string {
        return STARTS[action.action] === 'starts' ? this.#guard('chat_id' in action ? action.chat_id ?? null : null, false) : '';
    }
    /**
     * A choice of a model is on its way: what would start the agent, and what's
     * said in a call, waits until what this returns is called, or the connection
     * is lost. Then it goes in the order it was asked for. Where the choice
     * wasn't taken, nothing's started on a model the owner didn't mean; what
     * they said in a call that's on goes all the same, as it's nowhere else.
     */
    hold(): (isTaken: boolean) => void {
        this.#letGo(false);
        const held: Waiting[] = [];
        this.#choice = held;
        return isTaken => {
            if (this.#choice === held)
                this.#letGo(isTaken);
        };
    }
    #letGo(isTaken: boolean): void {
        const held = this.#choice ?? [];
        this.#choice = null;
        for (const { requestId, action, answer } of held) {
            this.#replies.delete(requestId);
            if (isTaken || STARTS[action.action] !== 'starts')
                void this.request(requestId, action).then(answer);
            else
                answer({ kind: 'unsent', detail: NOT_CHOSEN, held: 'choice' });
        }
    }
    /** Whether `action` waits for the choice that's on its way. A call's end does after what was said in it, and a new conversation after what was asked for in the one it ends. */
    #waits(action: UiAction): boolean {
        return STARTS[action.action] !== 'no' || (action.action === 'new_conversation' && this.#choice?.length !== 0) || (action.action === 'end_call' && this.#choice?.some(held => held.action.action === 'call_sound') === true);
    }
    /**
     * Send an action under the caller's request id. While one is waiting, the
     * same id gets the same answer and nothing is sent twice. One that would
     * start the agent isn't sent while the app has a reason not to, and what's
     * said in a call is silence then: a call that's sent nothing is over. Nor is
     * one longer than a frame sent: the host would end the connection (#1602).
     */
    request(requestId: string, action: UiAction): Promise<Reply> {
        const waiting = this.#replies.get(requestId);
        if (waiting !== undefined)
            return waiting;
        if (this.#phase !== 'open')
            return Promise.resolve({ kind: 'unsent', detail: NOT_CONNECTED });
        const why = this.held(action);
        if (why !== '')
            return Promise.resolve({ kind: 'unsent', detail: why, held: 'file' });
        const asked = action.action === 'call_sound' && this.#guard(null, true) !== '' ? { ...action, data: silence(action.data) } : action;
        const frame = encodeRequest({ type: 'action', request_id: requestId, action: asked });
        if (!fitsIn(frame, MOST_FRAME))
            return Promise.resolve({ kind: 'unsent', detail: TOO_LONG });
        const choice = this.#choice;
        if (choice !== null && this.#waits(action)) {
            const settled = new Promise<Reply>(answer => { choice.push({ requestId, action: asked, answer }); });
            this.#replies.set(requestId, settled);
            return settled;
        }
        const reply = new Promise<Reply>(resolve => { this.#settlers.set(requestId, resolve); });
        void reply.then(came => {
            if (came.kind === 'answered')
                this.#answered(asked, came.result);
        });
        this.#replies.set(requestId, reply);
        this.#transport.send(frame);
        return reply;
    }
    /** Calls `run` after `ms`, by the clock the app's waits on Hatchling are timed by, unless the returned cancel comes first. */
    after(run: () => void, ms: number): () => void {
        return this.#transport.wait(run, ms);
    }
    /** How many actions aren't answered yet. The broker takes them in order. */
    waiting(): number {
        return this.#settlers.size + (this.#choice?.length ?? 0);
    }
    /** Close for good. */
    dispose(): void {
        this.#lost({ kind: 'offline', detail: 'The app closed its connection.' }, 'ended');
        this.#transport.close();
        this.#listeners.clear();
    }
    #receive(text: string): void {
        const response = decodeResponse(text);
        if (response === undefined) {
            this.#fail(UNREADABLE);
            return;
        }
        if (this.#phase === 'greeting') {
            const handshake = readHandshake(response);
            if (handshake.status !== 'open') {
                this.#fail(handshake.message);
                return;
            }
            this.#greeting();
            this.#phase = 'open';
            this.#tries ??= 0;
            this.#stood = this.#transport.wait(() => { this.#tries = 0; }, STOOD_MS);
            this.#clock.opened();
            this.#grants = handshake.grants;
            this.#ledger.welcomed(handshake.keptTo);
            this.#keptTo = handshake.keptTo ?? -1;
            this.#awaitRest();
            const after = this.#ledger.reconnected();
            // What was missed is asked for first: who hears that it's open asks after that.
            this.#follow(after);
            this.#reached(after ?? -1);
            this.#update(READY);
            return;
        }
        switch (response.type) {
            case 'event': {
                if (!this.#isCaughtUp)
                    this.#awaitRest();
                const isOther = this.#ledger.heard(response);
                const mark = this.#ledger.afterSeq();
                if (mark !== null && response.seq <= mark) {
                    if (this.#reached(response.seq) || isOther)
                        this.#notify();
                    return;
                }
                // Told by its number, and not by whether all that was kept is in: that may only be waited for no more, and some of it still come.
                this.#clock.heard(Date.parse(response.ts), response.seq > this.#keptTo, { page: performance.now(), device: Date.now() });
                const broken = this.#sink(response);
                if (broken !== undefined) {
                    this.#fail(broken);
                    return;
                }
                this.#ledger.apply(response);
                this.#reached(response.seq);
                this.#notify();
                return;
            }
            case 'action_part':
                // One of an answer nothing waits for is dropped, as the answer is.
                if (this.#settlers.has(response.request_id))
                    this.#parts.set(response.request_id, [...this.#parts.get(response.request_id) ?? [], response.result]);
                return;
            case 'action_result': {
                const whole = wholeAnswer(this.#parts.get(response.request_id) ?? [], response.result);
                if (whole === undefined)
                    this.#fail(UNREADABLE);
                else
                    this.#settle(response.request_id, reply(whole));
                return;
            }
            case 'call':
                this.#calls(response);
                return;
            case 'welcome':
            case 'incompatible':
                this.#fail(REPEATED);
                return;
        }
    }
    /** This connection has said everything up to `seq`. Returns whether that's all that was kept, only now. */
    #reached(seq: number): boolean {
        if (this.#isCaughtUp || seq < this.#keptTo)
            return false;
        this.#allIn();
        return true;
    }
    /**
     * Waits for the rest of what was kept, from the last of it to come: a long
     * one takes a slow device a while. It ends, as whatever comes after the
     * newest that was kept says that's in.
     */
    #awaitRest(): void {
        this.#late();
        this.#late = this.#transport.wait(() => {
            this.#allIn();
            this.#notify();
        }, LATE_MS);
    }
    #allIn(): void {
        this.#late();
        this.#isCaughtUp = true;
        this.#ledger.settled();
    }
    /** End the connection from this side, saying why. */
    #fail(detail: string): void {
        this.#lost({ kind: 'unavailable', detail }, 'idle');
        this.#transport.close();
    }
    /** Close a greeting that's still waiting; its late callbacks are ignored. */
    #abandon(): void {
        this.#generation++;
        this.#greeting();
        this.#transport.close();
    }
    #lost(connection: ConnectionState, phase: 'idle' | 'ended'): void {
        this.#generation++;
        this.#greeting();
        this.#again();
        this.#stood();
        this.#late();
        this.#isCaughtUp = false;
        this.#phase = phase;
        for (const requestId of [...this.#settlers.keys()])
            this.#settle(requestId, { kind: 'unknown', detail: UNANSWERED });
        this.#letGo(false);
        this.#update(connection);
    }
    /** Answer a waiting request once; an answer for no waiting request is dropped. */
    #settle(requestId: string, reply: Reply): void {
        this.#settlers.get(requestId)?.(reply);
        this.#settlers.delete(requestId);
        this.#parts.delete(requestId);
        this.#replies.delete(requestId);
    }
    #update(connection: ConnectionState): void {
        // The same said again would be drawn, and read aloud, at each try.
        if (connection.kind === this.#connection.kind && connection.detail === this.#connection.detail)
            return;
        this.#connection = connection;
        this.#notify();
    }
    #notify(): void {
        for (const listener of [...this.#listeners])
            listener();
    }
}
