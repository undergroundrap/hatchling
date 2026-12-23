// Client-side replay reconciliation . Events carry strictly increasing
// sequence numbers. The ledger applies each one at most once, keeps the mark
// to resume from after a reconnect, and never presents a decided confirmation
// again, however often its request is replayed. One the broker closed without
// a decision (it lapsed, or was withdrawn) is the same: nothing can be decided
// on it, so it is never offered as waiting again.
//
// A broker that started again since numbers its events from later on, and holds
// none of what the earlier one asked. So a new connection asks again from the
// oldest request that still waits: what is replayed at or below the mark says
// the broker still holds it, and nothing of it that the broker holds none.
import type { ConfirmationRequest, Decision, UiAction, UiEvent } from './generated.js';
/** What applying one event did. */
export type Applied = 'applied' | 'duplicate';
export class EventLedger {
    #mark: number | undefined;
    /** What waits, each with the number of the event that offered it as it is. */
    readonly #pending = new Map<string, {
        readonly request: ConfirmationRequest;
        readonly seq: number;
    }>();
    /** Whether a new connection hasn't said yet that the broker still holds what waits. */
    #isUnsure = false;
    readonly #decided = new Map<string, Decision>();
    readonly #closed = new Set<string>();
    /** The `after_seq` to resume from: the highest sequence applied, or `null` before any. */
    afterSeq(): number | null {
        return this.#mark ?? null;
    }
    /**
     * A connection opened: the `after_seq` to begin it from. With requests
     * waiting it's just before the oldest of them, so that the broker shows
     * whether it still holds them.
     */
    reconnected(): number | null {
        const waiting = [...this.#pending.values()].map(({ seq }) => seq);
        this.#isUnsure = waiting.length > 0;
        return this.#isUnsure ? Math.min(...waiting) - 1 : this.afterSeq();
    }
    /** The first event of a connection, which has the number `seq`: the requests that waited are let go when nothing before it is held any more. One offered again waits again. */
    heard(seq: number): void {
        if (this.#isUnsure && this.#mark !== undefined && seq > this.#mark)
            this.#pending.clear();
        this.#isUnsure = false;
    }
    /** Whether the request waits for a decision. */
    waits(confirmationId: string): boolean {
        return this.#pending.has(confirmationId);
    }
    /** Apply one event. An event at or below the mark is a duplicate and changes nothing. */
    apply(event: UiEvent): Applied {
        if (this.#mark !== undefined && event.seq <= this.#mark)
            return 'duplicate';
        this.#mark = event.seq;
        const body = event.body;
        if (body.kind === 'confirmation')
            this.#offer(body, event.seq);
        else if (body.kind === 'confirmation_decided') {
            this.#decided.set(body.confirmation_id, body.decision);
            this.#pending.delete(body.confirmation_id);
        }
        else if (body.kind === 'confirmation_closed') {
            this.#closed.add(body.confirmation_id);
            this.#pending.delete(body.confirmation_id);
        }
        return 'applied';
    }
    #offer(request: ConfirmationRequest, seq: number): void {
        if (this.#decided.has(request.confirmation_id) || this.#closed.has(request.confirmation_id))
            return;
        const current = this.#pending.get(request.confirmation_id);
        if (current === undefined || request.revision > current.request.revision)
            this.#pending.set(request.confirmation_id, { request, seq });
    }
    /** Confirmations awaiting a decision, in the order they were first offered. */
    pending(): readonly ConfirmationRequest[] {
        return [...this.#pending.values()].map(({ request }) => request);
    }
    /** The decision recorded for a confirmation, if one was. */
    decision(confirmationId: string): Decision | undefined {
        return this.#decided.get(confirmationId);
    }
    /**
     * The action deciding a pending confirmation, at the revision and action
     * digest on screen. A
     * confirmation that is not pending (decided, closed, or never offered) gets
     * no action: a decision is never sent twice, and never to a closed request.
     */
    decide(confirmationId: string, decision: Decision, keep?: readonly number[]): UiAction | undefined {
        const request = this.#pending.get(confirmationId)?.request;
        if (request === undefined)
            return undefined;
        // The items kept of a batch, by place on this revision (WO-055); none named keeps them all.
        return { action: 'decide', confirmation_id: confirmationId, revision: request.revision, digest: request.digest, decision, ...(keep === undefined ? {} : { keep: [...keep] }) };
    }
}
