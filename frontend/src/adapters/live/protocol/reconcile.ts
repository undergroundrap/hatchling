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
/** A request that waits, with the number of the event that offered it as it is. */
interface Waiting {
    readonly request: ConfirmationRequest;
    readonly seq: number;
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
     * A connection opened: the `after_seq` to begin it from. With requests
     * waiting it's just before the oldest of them, so that the broker shows
     * whether it still holds them.
     *
     * A broker that started again may count from a lower number than the mark,
     * and what it says up to there is dropped here as a duplicate. Once the
     * broker says how far what it kept goes (`kept_to`), a mark above that is
     * let go of, here.
     */
    reconnected(): number | null {
        const waiting = [...this.#pending.values()];
        for (const one of waiting)
            this.#stand(one, one.standing === 'held' ? 'unsure' : one.standing);
        return waiting.length === 0 ? this.afterSeq() : Math.min(...waiting.map(({ seq }) => seq)) - 1;
    }
    /**
     * What `event` says of the requests that wait, a duplicate too: offered
     * again, one is held; passed over, it may not be. Returns whether that's
     * other than it was.
     */
    heard(event: UiEvent): boolean {
        let isOther = false;
        for (const one of this.#pending.values()) {
            const isIt = event.body.kind === 'confirmation' && event.body.confirmation_id === one.request.confirmation_id;
            const standing = isIt && event.seq >= one.seq ? 'held' : one.standing === 'unsure' && event.seq > one.seq ? 'missed' : one.standing;
            isOther ||= standing !== one.standing;
            this.#stand(one, standing);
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
