// What background work may not apply on its own, as the broker's review queue
// keeps it (WO-054): replacing or removing one of the owner's preferences,
// boundaries or commitments, a fact about who they are, something a loop
// couldn't settle, new guidance, and a memory the agent asked for after reading
// from outside, or in a background run (WO-057). Read when the connection opens
// and whenever the owner opens the Memory page; approved or rejected there, one
// at a time. A decision is recorded, not applied: the loop that proposed it
// applies an approved one, after checking that what it would change hasn't
// changed. A memory is the exception: the broker keeps it as it's approved, or
// says in the chat why it didn't.
import type { CommandResult } from '../../protocol/models.js';
import type { ReviewEntry, ReviewList, ReviewPort, TidyEntry } from '../../session/review.js';
import type { LiveClient } from './client.js';
import type { ReviewItem, ReviewKind, ReviewOp, ReviewResult, TidyCandidate } from './protocol/generated.js';
/** Each kind of proposal, as the page names it. */
const KINDS: Readonly<Record<ReviewKind, string>> = {
    replace: 'Would change a preference, boundary or commitment',
    remove: 'Would remove a preference, boundary or commitment',
    identity: 'About who you are',
    unresolved: 'Something it couldn’t settle on its own',
    guidance: 'New guidance for how the agent works',
    remember: 'Something to remember about you',
    tidy: 'Memories you might not need',
    forget: 'Something the agent would forget',
};
/** What became of a tidy's memory, as the page says it. */
const CHOSEN: Readonly<Record<NonNullable<TidyCandidate['choice']>, string>> = {
    kept: 'Kept.',
    forgotten: 'Forgotten.',
    changed: 'Not forgotten: it changed after this was proposed, or was already gone.',
};
/** Why a tidy proposes a memory, as the page says it. */
function whyOf(candidate: TidyCandidate): string {
    switch (candidate.why.why) {
        case 'unused': {
            const last = candidate.why.last_used;
            return last === undefined || last === null ? 'Not used by the agent in at least 90 days.' : `Last used ${new Date(last * 1000).toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' })}.`;
        }
        case 'due': return `Due to be checked again on ${candidate.why.check_by}.`;
        case 'duplicate': return 'A duplicate of another memory.';
    }
}
/** A tidy's memory as the page shows it. */
export function tidyOf(candidate: TidyCandidate): TidyEntry {
    return { words: candidate.words, why: whyOf(candidate), outcome: candidate.choice ? CHOSEN[candidate.choice] : '' };
}
/** Where a proposal stands, said under it. */
const OUTCOMES: Readonly<Record<ReviewItem['state'], string>> = {
    waiting: '',
    approved: 'You approved it. It’s applied the next time that work runs, once Hatchling has checked nothing it would change has changed.',
    rejected: 'You rejected it. Nothing changed.',
    stale: 'This isn’t needed any more: it has been kept since, or what it would change has changed.',
};
const APPROVED = 'Approved. It’s applied the next time that work runs.';
/**
 * A memory approved: the broker keeps it if it holds no secret the owner has
 * saved since, and says in the chat what became of it.
 */
const REMEMBERED_OUTCOME = 'You approved it. The chat says whether it was kept; if it was, the agent is given it from now on.';
const REMEMBERED = 'Approved. The chat says whether it was kept.';
/**
 * A forget approved (WO-068): the broker forgets it if it's still as it was
 * shown, and says in the chat what became of it.
 */
const FORGOTTEN_OUTCOME = 'You approved it. The chat says whether it was forgotten; if it was, you can restore it from your Memory page for 30 days.';
const FORGOTTEN = 'Approved. The chat says whether it was forgotten.';
/** The same of one of the owner's own messages (WO-081): it isn't kept to restore. */
const MESSAGE = 'A message of yours the agent would delete';
const DELETED_OUTCOME = 'You approved it. The chat says whether it was deleted; if it was, it’s gone for good.';
const DELETED = 'Approved. The chat says whether it was deleted.';
/** What approving `item` takes away. */
function forgetsOf(item: ReviewItem): ReviewEntry['forgets'] {
    return item.kind !== 'forget' ? null : item.target?.startsWith('said/') === true ? 'message' : 'memory';
}
/** Where an approved one stands. */
function approvedOutcome(item: ReviewItem): string {
    if (item.kind === 'remember')
        return REMEMBERED_OUTCOME;
    const forgets = forgetsOf(item);
    return forgets === null ? OUTCOMES.approved : forgets === 'message' ? DELETED_OUTCOME : FORGOTTEN_OUTCOME;
}
/** What approving one is answered. */
function approvedSaid(item: ReviewItem): string {
    if (item.kind === 'remember')
        return REMEMBERED;
    const forgets = forgetsOf(item);
    return forgets === null ? APPROVED : forgets === 'message' ? DELETED : FORGOTTEN;
}
const REJECTED = 'Rejected. Nothing changes.';
const GONE = 'That is no longer waiting for you.';
const DECIDED = 'That was already decided.';
const BAD_CHOICE = 'That choice doesn’t fit what’s waiting. Open Memory again to check.';
const TIDIED = 'Done. Only what you chose was forgotten.';
const REFUSED = 'This connection may not read or decide what waits for you.';
const UNEXPECTED = 'Hatchling answered with something else, so nothing is confirmed. Open Memory again to check.';
const OFF = 'Hatchling keeps nothing for you to review here: scheduled work is off.';
const FAILED = 'Hatchling couldn’t read or change what waits for you. `hatchling-broker doctor`, run as root, checks the install.';
/** The same of a decision: the broker made none. */
const NOT_DECIDED = 'Hatchling couldn’t do that, so it still waits for you. Try again in a moment. If it happens again, `hatchling-broker doctor`, run as root, checks the install.';
/** A proposal as the page shows it. */
export function entryOf(item: ReviewItem): ReviewEntry {
    const at = new Date(item.proposed_at);
    return {
        id: item.item_id,
        kind: forgetsOf(item) === 'message' ? MESSAGE : KINDS[item.kind],
        change: item.change,
        why: item.why,
        date: Number.isNaN(at.getTime()) ? '' : `Proposed ${at.toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' })}`,
        state: item.state,
        outcome: item.state === 'approved' ? approvedOutcome(item) : OUTCOMES[item.state],
        atOnce: item.kind === 'remember' || item.kind === 'forget',
        forgets: forgetsOf(item),
        candidates: (item.candidates ?? []).map(tidyOf),
        fields: item.fields ?? [],
    };
}
export class LiveReview implements ReviewPort {
    readonly #client: LiveClient;
    readonly #changed: () => void;
    readonly #nextId: () => string;
    #list: ReviewList = { kind: 'unread', entries: [] };
    #reading: Promise<void> | null = null;
    /** Reads begun: the last one says what's so, and one it overtook nothing. */
    #reads = 0;
    #ready = false;
    constructor(client: LiveClient, changed: () => void, nextId: () => string) {
        this.#client = client;
        this.#changed = changed;
        this.#nextId = nextId;
        client.subscribe(() => this.#watch());
    }
    current(): ReviewList {
        return this.#list;
    }
    /** Read it again, unless it's being read. */
    opened(): void {
        if (this.#ready && this.#reading === null)
            void this.refresh();
    }
    refresh(): Promise<void> {
        const reading = this.#read().finally(() => {
            if (this.#reading === reading)
                this.#reading = null;
        });
        this.#reading = reading;
        return reading;
    }
    async #read(): Promise<void> {
        const read = ++this.#reads;
        const outcome = await this.#ask({ op: 'list' });
        if (read !== this.#reads)
            return;
        // What it said before still counts while it can't be read again.
        const { entries } = this.#list;
        if (typeof outcome === 'string')
            this.#list = { kind: 'failed', detail: outcome, entries };
        else if (outcome.result === 'listed')
            this.#list = { kind: 'read', entries: outcome.items.map(entryOf) };
        // With scheduled work off, nothing runs in the background to propose anything.
        else if (outcome.result === 'off')
            this.#list = { kind: 'read', entries: [] };
        else
            this.#list = { kind: 'failed', detail: this.#says(outcome), entries };
        this.#changed();
    }
    async decide(id: string, approve: boolean): Promise<CommandResult> {
        const outcome = await this.#ask({ op: 'decide', item_id: id, approve });
        if (typeof outcome === 'string')
            return { ok: false, message: outcome };
        this.#took(outcome);
        // Whatever the answer, the list may have moved on: read it again.
        if (outcome.result === 'decided' || outcome.result === 'not_waiting' || outcome.result === 'not_found')
            await this.refresh();
        if (outcome.result === 'decided')
            return { ok: true, message: approve ? approvedSaid(outcome.item) : REJECTED };
        return { ok: false, message: outcome.result === 'failed' ? NOT_DECIDED : this.#says(outcome) };
    }
    async tidy(id: string, forget: readonly number[]): Promise<CommandResult> {
        const outcome = await this.#ask({ op: 'tidy', item_id: id, forget: [...forget] });
        if (typeof outcome === 'string')
            return { ok: false, message: outcome };
        this.#took(outcome);
        if (outcome.result === 'decided' || outcome.result === 'not_waiting' || outcome.result === 'not_found')
            await this.refresh();
        return outcome.result === 'decided' ? { ok: true, message: TIDIED } : { ok: false, message: this.#says(outcome) };
    }
    /** One that was decided doesn't wait any more, even if the list can't be read again. */
    #took(outcome: ReviewResult): void {
        if (outcome.result !== 'decided')
            return;
        const decided = entryOf(outcome.item);
        this.#list = { ...this.#list, entries: this.#list.entries.map(entry => entry.id === decided.id ? decided : entry) };
    }
    #says(outcome: ReviewResult): string {
        switch (outcome.result) {
            case 'bad_choice': return BAD_CHOICE;
            case 'not_found': return GONE;
            case 'not_waiting': return DECIDED;
            case 'off': return OFF;
            case 'failed': return FAILED;
            default: return UNEXPECTED;
        }
    }
    /** The broker's answer to `op`, or a sentence when there was none. */
    async #ask(op: ReviewOp): Promise<ReviewResult | string> {
        const reply = await this.#client.request(this.#nextId(), { action: 'manage_review', op });
        if (reply.kind !== 'answered')
            return reply.detail;
        if (reply.result.result === 'refused')
            return REFUSED;
        return reply.result.result === 'review' ? reply.result.outcome : UNEXPECTED;
    }
    /** Read it each time the connection opens: what was read over an earlier one is what it last said, no more. */
    #watch(): void {
        const ready = this.#client.connection().kind === 'ready';
        if (ready && !this.#ready) {
            this.#list = { kind: 'unread', entries: this.#list.entries };
            void this.refresh();
        }
        this.#ready = ready;
    }
}
