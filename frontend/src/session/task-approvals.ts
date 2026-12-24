/** Optional frontend capability, separate from the frozen product protocol.
 * A live implementation must return authoritative requests, validate the exact
 * revision and scope, deduplicate attempts, and persist decisions server-side.
 * Neither an optimistic click nor a lost response is an approval. */
export type ApprovalDecision = 'once' | 'task' | 'day' | 'always' | 'deny';
/** `decided`: it was, and how isn't known. */
export type ApprovalStatus = 'pending' | 'allowed-once' | 'allowed-task' | 'allowed-day' | 'allowed-always' | 'denied' | 'expired' | 'cancelled' | 'decided';
/** One field of what a request asks, and who stated it: the broker resolved it, or the agent wrote it. */
export interface ReviewField {
    readonly label: string;
    readonly value: string;
    readonly source: 'broker' | 'agent';
    /** Whether it's a program: shown whole, in lines with their numbers. */
    readonly code?: boolean;
}
/** One thing a request asks for, followed from one revision to the next by its words. */
export interface ItemOrigin {
    /** The same on each revision that has it, and no other item's. */
    readonly id: string;
    /** On the request as it was first asked, or added since. Not known, where its first revision never got here. */
    readonly arrived: 'first' | 'later' | 'unknown';
}
export interface TaskApproval {
    readonly id: string;
    readonly revision: number;
    readonly chatId: string;
    readonly threadId: string;
    readonly kind: 'network' | 'tool' | 'connector';
    readonly title: string;
    readonly description: string;
    readonly resource: string;
    readonly detail: string;
    readonly scopes: readonly ('once' | 'task' | 'day' | 'always')[];
    /** The grant a standing yes would make, as its source names it: `web.visit:https://a.example`. */
    readonly grantKey?: string;
    /** What approving it does, when its source says: the one approve button's words, for Allow once. */
    readonly approveLabel?: string;
    readonly status: ApprovalStatus;
    /**
     * Why one that's pending may not be any more, when its source can't tell:
     * its time ran out with nobody there to close it, or the app missed a
     * stretch of what was said.
     */
    readonly doubt?: 'late' | 'missed';
    readonly time: string;
    /** When it was asked, as RFC 3339, when its source says: `time` has no day. */
    readonly askedAt?: string;
    /** Until when it waits for an answer, as RFC 3339, when it says: `resource` words it as on the day it was asked. */
    readonly waitsUntil?: string;
    readonly report: string;
    /** The request's fields, when its source states them: shown whole, in review order. */
    readonly fields?: readonly ReviewField[];
    /** Each thing a batch asks for, in order, with its own fields (WO-055): the memories on one card. */
    readonly items?: readonly (readonly ReviewField[])[];
    /** Where each of `items` comes from, by its place. A source that says nothing of it never adds one to a request that waits. */
    readonly origins?: readonly ItemOrigin[];
}
export interface ApprovalAttempt {
    readonly id: string;
    readonly requestId: string;
    readonly revision: number;
    readonly decision: ApprovalDecision;
    /** The items kept of a batch, by place on this revision (WO-055); none named keeps them all. */
    readonly keep?: readonly number[];
}
export interface ApprovalResult {
    readonly state: 'accepted' | 'rejected' | 'unknown';
    readonly detail: string;
    /** This answer was rejected because the request was decided before it came: something may have been done for that decision. */
    readonly isDecided?: true;
}
export type ApprovalScenario = 'network' | 'multiple' | 'batch' | 'script' | 'expired' | 'failed' | 'unknown' | 'lapsed';
export interface TaskApprovalPort {
    getSnapshot(): readonly TaskApproval[];
    subscribe(listener: () => void): () => void;
    respond(attempt: ApprovalAttempt): Promise<ApprovalResult>;
    /** Reconcile only. Must never replay a decision or grant permission. Says `unanswered` when it's sure that no decision was taken, so that one can be given. */
    refresh(requestId: string): Promise<'unanswered' | undefined | void>;
    /** Whether all that waits is known by now; it is, on a source that doesn't say. */
    caughtUp?(): boolean;
    /** Scripted local demonstrations only; absent on a live implementation. */
    preview?(scenario: ApprovalScenario, chatId: string): void;
}
