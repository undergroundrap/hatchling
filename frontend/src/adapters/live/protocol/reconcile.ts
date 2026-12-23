// Client-side replay reconciliation . Events carry strictly increasing
// sequence numbers. The ledger applies each one at most once, keeps the mark
// to resume from after a reconnect, and never presents a decided confirmation
// again, however often its request is replayed. One the broker closed without
// a decision (it lapsed, or was withdrawn) is the same: nothing can be decided
// on it, so it is never offered as waiting again.
import type { ConfirmationRequest, Decision, UiAction, UiEvent } from './generated.js';
/** What applying one event did. */
export type Applied = 'applied' | 'duplicate';
export class EventLedger {
    #mark: number | undefined;
    readonly #pending = new Map<string, ConfirmationRequest>();
    readonly #decided = new Map<string, Decision>();
    readonly #closed = new Set<string>();
    /** The `after_seq` to resume from: the highest sequence applied, or `null` before any. */
    afterSeq(): number | null {
        return this.#mark ?? null;
    }
    /**
     * The newest event the broker keeps for the app as it's welcomed, or none.
     * One before the mark says the numbers began anew (the clock was set back
     * before a restart, or the log was replaced), or that what was last applied
     * isn't kept any more: the mark then stands for nothing, and is dropped, so
     * that everything kept is asked for again. What was decided stays decided.
     */
    welcomed(keptTo: number | null): void {
        if (this.#mark !== undefined && (keptTo === null || keptTo < this.#mark))
            this.#mark = undefined;
    }
    /** Apply one event. An event at or below the mark is a duplicate and changes nothing. */
    apply(event: UiEvent): Applied {
        if (this.#mark !== undefined && event.seq <= this.#mark)
            return 'duplicate';
        this.#mark = event.seq;
        const body = event.body;
        if (body.kind === 'confirmation')
            this.#offer(body);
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
    #offer(request: ConfirmationRequest): void {
        if (this.#decided.has(request.confirmation_id) || this.#closed.has(request.confirmation_id))
            return;
        const current = this.#pending.get(request.confirmation_id);
        if (current === undefined || request.revision > current.revision)
            this.#pending.set(request.confirmation_id, request);
    }
    /** Confirmations awaiting a decision, in the order they were first offered. */
    pending(): readonly ConfirmationRequest[] {
        return [...this.#pending.values()];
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
        const request = this.#pending.get(confirmationId);
        if (request === undefined)
            return undefined;
        // The items kept of a batch, by place on this revision (WO-055); none named keeps them all.
        return { action: 'decide', confirmation_id: confirmationId, revision: request.revision, digest: request.digest, decision, ...(keep === undefined ? {} : { keep: [...keep] }) };
    }
}
