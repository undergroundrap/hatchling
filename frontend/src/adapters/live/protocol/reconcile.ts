// Client-side replay reconciliation . Events carry strictly increasing
// sequence numbers. The ledger applies each one at most once, keeps the mark
// to resume from after a reconnect, and never presents a decided confirmation
// again, however often its request is replayed. One the broker closed without
// a decision (it lapsed, or was withdrawn) is the same: nothing can be decided
// on it, so it is never offered as waiting again.
//
// A new connection asks again from the oldest request that waits. One that's
// said again is held still. One that isn't, though something after it is or all
// that was kept is in, may be gone, as a broker that started again holds none of what the earlier one asked;
// or its event was one of the oldest, and the broker let that go and holds the
// request. The app can't tell those apart, so it keeps the request and says so.
import type { ConfirmationRequest, Decision, UiAction, UiEvent } from './generated.js';
/** What applying one event did. */
export type Applied = 'applied' | 'duplicate';
/**
 * What's known of a request that waits: `held` by the broker, which offered it
 * over this connection; `unsure`, until this connection says; or `missed`, when
 * what this connection says began after it, or is all in without it.
 */
export type Standing = 'held' | 'unsure' | 'missed';
/** A request that waits, with the number of the event that offered it as it is: `null` once the numbers it was from may have begun anew. */
interface Waiting {
    readonly request: ConfirmationRequest;
    readonly seq: number | null;
    readonly standing: Standing;
}
export class EventLedger {
    #mark: number | undefined;
    readonly #pending = new Map<string, Waiting>();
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
     * What waits still does, and its own number stands for nothing either.
     */
    welcomed(keptTo: number | null): void {
        if (this.#mark === undefined || keptTo !== null && keptTo >= this.#mark)
            return;
        this.#mark = undefined;
        for (const [id, one] of this.#pending)
            this.#pending.set(id, { ...one, seq: null });
    }
    /**
     * A connection opened: the `after_seq` to begin it from. With requests
     * waiting it's just before the oldest of them, so that the broker shows
     * whether it still holds them. One without a number has none to begin
     * from: all up to the mark was heard without it since the numbers began
     * anew, and with no mark yet everything is asked for.
     */
    reconnected(): number | null {
        let after = this.afterSeq();
        for (const one of [...this.#pending.values()]) {
            this.#stand(one, one.standing === 'held' ? 'unsure' : one.standing);
            after = after === null || one.seq === null ? after : Math.min(after, one.seq - 1);
        }
        return after;
    }
    /**
     * What `event` says of the requests that wait, a duplicate too: offered
     * again, one is held; passed over, it may not be. Returns whether that's
     * other than it was.
     */
    heard(event: UiEvent): boolean {
        let isOther = false;
        for (const [id, one] of [...this.#pending]) {
            if (event.body.kind === 'confirmation' && event.body.confirmation_id === id && event.body.revision >= one.request.revision) {
                isOther ||= one.standing !== 'held';
                this.#pending.set(id, { ...one, seq: one.seq ?? event.seq, standing: 'held' });
            }
            else if (one.standing === 'unsure' && one.seq !== null && event.seq > one.seq) {
                isOther = true;
                this.#stand(one, 'missed');
            }
        }
        return isOther;
    }
    /** All that the broker kept is in: a request that wasn't offered again among it may be gone. */
    settled(): void {
        for (const one of this.#pending.values())
            this.#stand(one, one.standing === 'unsure' ? 'missed' : one.standing);
    }
    #stand(one: Waiting, standing: Standing): void {
        if (standing !== one.standing)
            this.#pending.set(one.request.confirmation_id, { ...one, standing });
    }
    /** What's known of a request that waits for a decision: nothing of any other. */
    standing(confirmationId: string): Standing | undefined {
        return this.#pending.get(confirmationId)?.standing;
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
            this.#pending.set(request.confirmation_id, { request, seq, standing: 'held' });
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
