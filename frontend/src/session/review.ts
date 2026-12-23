// What background work may not apply on its own, waiting on the Memory page
// for the owner: Hatchling's review queue (WO-054). A loop proposes, and the
// owner approves or rejects. Never a Command: no Command decides one, so
// nothing but the owner's own click on the page can.
import type { CommandResult } from '../protocol/models.js';
import type { ReviewField } from './task-approvals.js';
/** One proposal, as the page shows it. */
export interface ReviewEntry {
    readonly id: string;
    /** What kind of change, in the page's words. */
    readonly kind: string;
    /** What would change, in the loop's words. */
    readonly change: string;
    /** Why, in the loop's words. */
    readonly why: string;
    /** When it was proposed. */
    readonly date: string;
    readonly state: 'waiting' | 'approved' | 'rejected' | 'stale';
    /** Where a decided one stands, in the page's words. */
    readonly outcome: string;
    /** Whether approving it applies it at once, as a memory to keep does, rather than when its work next runs. */
    readonly atOnce: boolean;
    /** A tidy's memories (WO-062), each kept or forgotten by the owner: empty for any other kind. */
    readonly candidates: readonly TidyEntry[];
    /** What approving a memory keeps or retires beside its words and its reason: empty for anything else. */
    readonly fields: readonly ReviewField[];
}
/** One memory a tidy proposes the owner might forget, as the page shows it. */
export interface TidyEntry {
    /** Its words, as kept. */
    readonly words: string;
    /** Why it's proposed, in the page's words. */
    readonly why: string;
    /** What became of it, once decided, in the page's words: empty until then. */
    readonly outcome: string;
}
/** The list as last read: not yet, couldn't be, or what the broker keeps, the newest first. */
export type ReviewList = {
    readonly kind: 'unread';
} | {
    readonly kind: 'failed';
    readonly detail: string;
} | {
    readonly kind: 'read';
    readonly entries: readonly ReviewEntry[];
};
/** The proposals in `list` that wait for the owner: what the Memory page shows as waiting is what's counted. */
export function waitingIn(list: ReviewList | undefined): readonly ReviewEntry[] {
    return list?.kind === 'read' ? list.entries.filter(entry => entry.state === 'waiting') : [];
}
export interface ReviewPort {
    current(): ReviewList;
    /** Approve the waiting proposal `id`, or reject it. */
    decide(id: string, approve: boolean): Promise<CommandResult>;
    /** Decide the waiting tidy `id` (WO-062): forget the memories at the places in `forget`, keep the rest. */
    tidy(id: string, forget: readonly number[]): Promise<CommandResult>;
    /** The owner opened the Memory page: read it again, since loops propose without the app being told. */
    opened(): void;
}
