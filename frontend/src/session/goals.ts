// Closing one of the owner's goals, as reached or set aside. Connected to
// Hatchling a closed goal is kept, and can't be reopened, so how it ended is
// asked when it's closed. Never a Command: a Command's close names no ending,
// and its update no category.
import type { CommandResult, GoalCategory } from '../protocol/models.js';
/** Whether the owner's goals were read: not yet, read, couldn't be, or no goals on this install. */
export type GoalListView = 'unread' | 'read' | 'failed' | 'off';
export interface GoalsPort {
    /** Whether the list of goals was read. One that couldn't be leaves those last read. */
    listed(): GoalListView;
    /** Whether that list was read on this connection: not since it was lost, until it's read again. */
    fresh(): boolean;
    /** Reads the list again for the search, as it opens: not before the app is connected, which reads it. */
    opened(): Promise<void>;
    /** Change the open goal `id`: its words, and the part of life it's for when that's named. Another device may have changed one that isn't. */
    update(id: string, title: string, detail: string, category?: GoalCategory): Promise<CommandResult>;
    /** Close the goal `id`, `achieved` or set aside. */
    close(id: string, achieved: boolean): Promise<CommandResult>;
}
