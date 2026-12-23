import type { ApprovalAttempt, ApprovalDecision, ApprovalResult, TaskApproval, TaskApprovalPort } from '../../session/task-approvals.js';
export interface ApprovalFeedback {
    readonly phase: 'submitting' | 'checking' | 'unknown' | 'error';
    readonly detail: string;
    readonly revision: number;
    /** Hatchling has no record of the answer, which is said in place of any doubt that it has the request. */
    readonly isUnrecorded?: true;
}
/** An answer that reached a request too late, so that nothing was decided; or whose request closed before it was known what came of it. The person is told which. */
export interface ApprovalNotice {
    readonly id: string;
    readonly chatId: string;
    readonly title: string;
    readonly detail: string;
    /** Whether the answer was taken isn't known. */
    readonly isUnconfirmed?: true;
    /** It wasn't, as the request was decided before: `known` is how, once the request shows it. */
    readonly isDecided?: true;
    readonly known?: TaskApproval['status'];
}
const UNCONFIRMED = 'This request closed, and Hatchling didn’t say whether your answer reached it. It may have: look at what was done before you ask again.';
const UNANSWERED = 'Hatchling has no record of your answer. If you answer again, only one counts.';
const isDecided = (request: TaskApproval): boolean => request.status === 'denied' || request.status.startsWith('allowed-');
/** UI-only in-flight state. Authoritative permission decisions stay in the adapter. */
export class ApprovalReview {
    private readonly feedback = new Map<string, ApprovalFeedback>();
    /** By request: kept until dismissed, since the request itself has left the queue. */
    private readonly unanswered = new Map<string, ApprovalNotice>();
    private readonly attempts = new Map<string, ApprovalAttempt>();
    private readonly unsubscribe: (() => void) | undefined;
    private readonly timers = new Set<ReturnType<typeof setTimeout>>();
    private readonly prefix = `approval-${Date.now()}-${Math.random().toString(36).slice(2)}`;
    private serial = 0;
    private disposed = false;
    /** `changed` is told of what the owner does; `streamed` of what the port hears, and may wait to draw it. */
    constructor(readonly port: TaskApprovalPort | undefined, private readonly changed: () => void, private readonly timeoutMs = 12000, streamed: () => void = changed) {
        this.unsubscribe = port?.subscribe(() => { this.sync(); streamed(); });
    }
    get requests(): readonly TaskApproval[] { return this.port?.getSnapshot() ?? []; }
    state(id: string): ApprovalFeedback | undefined { return this.feedback.get(id); }
    pending(chatId?: string): readonly TaskApproval[] { return this.requests.filter(item => item.status === 'pending' && (!chatId || item.chatId === chatId)); }
    /** Whether something that waits may still be on its way. */
    get isComing(): boolean { return this.port?.caughtUp?.() === false; }
    /** The answers that reached a closed request, oldest first: each says nothing was decided, or that it isn't known. */
    notices(chatId?: string): readonly ApprovalNotice[] {
        return [...this.unanswered.values()].filter(item => !chatId || item.chatId === chatId).map(notice => {
            const known = notice.isDecided && this.requests.find(item => item.id === notice.id && isDecided(item));
            return known ? { ...notice, known: known.status } : notice;
        });
    }
    dismiss(id: string): void {
        if (this.unanswered.delete(id))
            this.changed();
    }
    private sync(): void {
        for (const [id, feedback] of this.feedback) {
            const request = this.requests.find(item => item.id === id);
            if (!request || request.status !== 'pending' || request.revision !== feedback.revision) {
                this.feedback.delete(id);
                this.attempts.delete(id);
                if (request && (feedback.phase === 'unknown' || feedback.phase === 'checking'))
                    this.unconfirmed(request);
            }
        }
        // What the broker kept of it says what came of the answer after all.
        for (const [id, notice] of this.unanswered)
            if (notice.isUnconfirmed && this.requests.some(item => item.id === id && isDecided(item)))
                this.unanswered.delete(id);
    }
    /** The request closed with an answer to it whose end isn't known: that's said, unless the request itself shows it. */
    private unconfirmed(request: TaskApproval): void {
        if (request.status !== 'pending' && !isDecided(request))
            this.unanswered.set(request.id, { id: request.id, chatId: request.chatId, title: request.description, detail: UNCONFIRMED, isUnconfirmed: true });
    }
    /** Answer `request`; for a batch, `keep` names the items kept by place (WO-055), and none named keeps them all. */
    async respond(request: TaskApproval, decision: ApprovalDecision, keep?: readonly number[]): Promise<void> {
        const current = this.requests.find(item => item.id === request.id);
        const feedback = this.feedback.get(request.id);
        if (!this.port || !current || current.status !== 'pending' || current.revision !== request.revision || (feedback && feedback.phase !== 'error'))
            return;
        if (decision !== 'deny' && !current.scopes.includes(decision))
            return;
        // An explicitly rejected attempt is safe to try again. Unknown attempts are not.
        const attempt: ApprovalAttempt = { id: `${this.prefix}-${++this.serial}`, requestId: request.id, revision: request.revision, decision, ...(keep === undefined ? {} : { keep }) };
        this.attempts.set(request.id, attempt);
        this.feedback.set(request.id, { phase: 'submitting', detail: 'Saving your decision…', revision: request.revision });
        this.changed();
        const result = await this.watch(Promise.resolve().then(() => this.port?.respond(attempt) ?? { state: 'rejected', detail: 'Approval service unavailable.' }));
        // Another attempt took this one's place: its answer is not this
        // request's any more. An attempt that is simply gone is different:
        // the request stopped waiting while the answer was on its way, and
        // what came of the answer is still owed to the person.
        const latest = this.attempts.get(request.id);
        if (this.disposed || (latest !== undefined && latest.id !== attempt.id))
            return;
        this.sync();
        if (this.requests.some(item => item.id === request.id && item.status === 'pending' && item.revision === request.revision)) {
            this.feedback.set(request.id, { phase: result.state === 'rejected' ? 'error' : 'unknown', revision: request.revision, detail: result.state === 'accepted' ? 'Decision received; waiting for its confirmed status. Check status before continuing.' : result.detail });
        }
        else if (result.state === 'rejected') {
            // The request closed under the answer, so it has left the queue as
            // a decided one does. The person is told nothing was decided,
            // never left to think their answer took.
            this.unanswered.set(request.id, { id: request.id, chatId: request.chatId, title: request.description, detail: result.detail, ...(result.isDecided ? { isDecided: true } : {}) });
        }
        else if (result.state === 'unknown') {
            const closed = this.requests.find(item => item.id === request.id);
            if (closed)
                this.unconfirmed(closed);
        }
        this.changed();
    }
    async check(id: string): Promise<void> {
        const request = this.requests.find(item => item.id === id);
        const current = this.feedback.get(id);
        if (!this.port || !request || request.status !== 'pending' || current?.phase === 'checking' || current?.phase === 'submitting')
            return;
        this.feedback.set(id, { phase: 'checking', detail: 'Checking the decision status…', revision: request.revision });
        this.changed();
        const result = await this.watch(Promise.resolve().then(() => this.port?.refresh(id)).then((said): ApprovalResult => said === 'unanswered' ? { state: 'rejected', detail: UNANSWERED } : { state: 'accepted', detail: '' }));
        if (this.disposed)
            return;
        this.sync();
        if (this.requests.some(item => item.id === id && item.status === 'pending' && item.revision === request.revision))
            this.feedback.set(id, { ...(result.detail === UNANSWERED ? { isUnrecorded: true } : {}), phase: result.state === 'rejected' ? 'error' : 'unknown', revision: request.revision, detail: result.state !== 'accepted' ? result.detail : 'The decision is still not confirmed. No decision was resent. Check again shortly.' });
        this.changed();
    }
    private watch(operation: Promise<ApprovalResult>): Promise<ApprovalResult> {
        const unknown: ApprovalResult = { state: 'unknown', detail: 'Decision not confirmed. It may have been received. Check status; do not approve again.' };
        return new Promise(resolve => {
            const timer = setTimeout(() => { this.timers.delete(timer); resolve(unknown); }, this.timeoutMs);
            this.timers.add(timer);
            void operation.then(result => { clearTimeout(timer); this.timers.delete(timer); resolve(result); }, () => { clearTimeout(timer); this.timers.delete(timer); resolve(unknown); });
        });
    }
    dispose(): void {
        this.disposed = true;
        this.unsubscribe?.();
        for (const timer of this.timers)
            clearTimeout(timer);
        this.timers.clear();
        this.unanswered.clear();
    }
}
