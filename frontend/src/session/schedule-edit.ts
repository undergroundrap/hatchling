// Changing a schedule the owner wrote, on the Schedule page. Like what needs
// them there, it's never a Command: what runs without them is theirs alone to
// change.
import type { CommandResult } from '../protocol/models.js';
/** What the owner may change of a schedule. */
export interface SchedulePlan {
    readonly task: string;
    /** When it runs, as the schedule form writes it. */
    readonly when: string;
    /** Where its results go. */
    readonly channel: string;
}
/**
 * A schedule as the form changes it: as it is now, in its own time zone, with
 * where its results may go; or why it can't be changed yet; or that it's the
 * Feed page's own, changed there.
 */
export type ScheduleEditing = SchedulePlan & {
    readonly kind: 'form';
    readonly zone: string;
    /** That it runs a script the owner approved: what the form calls the task is then only its name. */
    readonly isScript: boolean;
    readonly channels: readonly {
        readonly id: string;
        readonly label: string;
    }[];
    /** Change it from what it was here to `change`: not `ok` when it isn't changed, or that isn't known, and why. */
    readonly save: (change: SchedulePlan) => Promise<CommandResult>;
} | {
    readonly kind: 'waits';
    readonly why: string;
} | {
    readonly kind: 'feed';
};
export interface ScheduleEditPort {
    /** The schedule `id`, to be changed: none when it can't be, as its task isn't the owner's. */
    editing(id: string): ScheduleEditing | undefined;
}
