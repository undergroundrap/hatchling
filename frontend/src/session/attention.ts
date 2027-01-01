// Scheduled work that needs the owner: a run cut short when Hatchling stopped,
// held until they decide, and a result kept because it failed or couldn't be
// delivered. No scheduled run ends silently: each one is delivered, told as a
// failure, or listed here. Work that starts on an event is listed too while
// it's on hold. Like a new conversation, it's never a Command: what
// runs again is the owner's to decide.
import type { CommandResult } from '../protocol/models.js';
/** What a schedule is called when its task isn't the owner's own words to be shown. */
export const HIDDEN_TASK = 'Scheduled work (its task isn’t shown: you didn’t write it here)';
/** The same, for work that starts on an event. */
export const HIDDEN_HOOK = 'Work that starts on an event (its task isn’t shown: you didn’t write it here)';
/** The item that says the schedules can't be read. */
export const SCHEDULES_UNREAD_ID = 'unread:schedules';
/** The list of schedules, among those that couldn't be read, in the page's words. */
export const SCHEDULES_LIST = 'your scheduled work';
/** What's said where Hatchling runs no scheduled work: it's off, not out of reach. */
export const SCHEDULER_OFF = 'Scheduled work isn’t turned on in Hatchling’s settings, so nothing runs at a set time.';
/** What the owner can do about an item. */
export type AttentionAction = 'retry' | 'resolve' | 'dismiss';
export interface AttentionItem {
    readonly id: string;
    /** The work, by its task when the owner wrote it. */
    readonly title: string;
    /** What happened, in the broker's words. */
    readonly detail: string;
    /** When it was due, on the person's clock; empty for work that starts on an event, as it's never due, and for what can't be read. */
    readonly when: string;
    /** A result that couldn't be delivered, as the run wrote it; otherwise none. */
    readonly result: string | null;
    /** None for what can't be read: it isn't put right here. */
    readonly actions: readonly AttentionAction[];
}
/** Whether the list of schedules was read: not yet, read, or couldn't be. One that couldn't be leaves those last read. */
export type ScheduleListView = 'unread' | 'read' | 'failed';
/** Whether that's all there is: not read yet since the app connected, all of it read, or some of it not read. */
export type AttentionView = 'unread' | 'read' | 'failed';
/** When a schedule runs next, as Hatchling said it, in milliseconds. */
export interface NextRun {
    readonly at: number;
    /** The time it was planned for before that: none where its timing doesn't say. */
    readonly before: number | null;
    /** What time it is: by Hatchling's clock where that's known, or else by this device's (`byDevice`), which may be wrong. */
    readonly now: number;
    readonly byDevice: boolean;
    /** When Hatchling was asked, by the same clock. */
    readonly readAt: number;
    /** That it surely was no earlier than this, by the times Hatchling itself gave: without any, it's before all else. */
    readonly heardAt: number;
    /** Whether it runs only once: Hatchling still gives that time while it runs, so past it, it may be running. */
    readonly once: boolean;
}
/** What a schedule that runs a script shows of it (WO-079). */
export interface ScheduledScript {
    /** The file it was taken from: what runs is the copy the owner approved. */
    readonly file: string;
    /** That it's stopped until its owner starts it: enough of its runs failed in a row, or it came back from a backup. */
    readonly isStopped: boolean;
}
/** The run of a schedule that's going on now (#1584). */
export interface RunningNow {
    /** That run alone: a later one of the same schedule has another name. */
    readonly run: string;
    /** When it started, on the person's clock. */
    readonly since: string;
}
/** Where a schedule's run that ran out got to, in the agent's own words. */
export interface RunNote {
    /** Text, and nothing else: no markup of it runs, and no link of it leads anywhere. */
    readonly text: string;
    /** When that run ended, on the person's clock. */
    readonly at: string;
    /** Whether only its beginning was kept. */
    readonly isCut: boolean;
}
/** The approved copy of a script, whole, or why it can't be shown. */
export type ScriptText = {
    readonly kind: 'script';
    readonly text: string;
} | {
    readonly kind: 'none';
    readonly why: string;
};
export interface AttentionPort {
    /** The run of the schedule `id` that's going on now: none when none is, or while Hatchling can't be asked. */
    running?(id: string): RunningNow | undefined;
    /** Stop the run `run` of the schedule `id`, and no other: the schedule stays. */
    stopRun?(id: string, run: string): Promise<CommandResult>;
    /** How far a run of the schedule `id` that stopped before it was finished got: none when nothing is kept of it. */
    note?(id: string): RunNote | undefined;
    /** Read those again: Hatchling lets go of them without the app being told. */
    readNotes?(): Promise<void>;
    /** Whether Hatchling said that it can't read them: none is shown then, and there may be some. */
    notesUnread?(): boolean;
    /** Clear what's kept of it. The schedule stays. */
    clearNote?(id: string): Promise<CommandResult>;
    /** The script the schedule `id` runs: none for one an agent does. */
    script?(id: string): ScheduledScript | undefined;
    /** Read that script back, as the owner approved it. */
    readScript?(id: string): Promise<ScriptText>;
    /** When the schedule `id` runs next: none for one that's held or isn't planned, or while the list isn't read. */
    nextRun?(id: string): NextRun | undefined;
    /** Whether the schedules were read, as last asked. */
    listed?(): ScheduleListView;
    /** Whether Hatchling runs no scheduled work at all, as last asked: there's nothing to read then. */
    isOff?(): boolean;
    /** Read them, and what waits for the owner, again: whether all of it could be. */
    retry?(): Promise<boolean>;
    /** What needs the owner, oldest first. */
    items(): readonly AttentionItem[];
    /** How that list was last read, so that none in it isn't taken for nothing waiting. */
    view(): AttentionView;
    /** The lists some of it comes from that couldn't be read, in the page's words. What they last gave is still among the items. */
    missing?(): readonly string[];
    /** The owner opened a page that shows it: read it again. */
    opened(): void;
    /** Do `action` about the item `id`. */
    act(id: string, action: AttentionAction): Promise<CommandResult>;
    /** Whether the schedule `id` keeps running while Hatchling is paused for the owner's being away (WO-070): none when it can't be marked, as its task isn't the owner's. */
    keepsRunning?(id: string): boolean | undefined;
    /** Mark the schedule `id` to keep running while the owner is away, or unmark it. */
    keepRunning?(id: string, on: boolean): Promise<CommandResult>;
}
