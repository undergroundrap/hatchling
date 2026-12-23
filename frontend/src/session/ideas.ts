// The owner's Ideas page, connected to Hatchling: what the agent suggests it
// could do for them, in its own words. Nothing runs from a suggestion; starting
// one fills their chat box with it, for them to read and send. Asking for ideas
// now is a one-off run for the page, which only they can start. Never a
// Command: no Command asks for ideas.
import type { CommandResult } from '../protocol/models.js';
/** The page as last read: not yet, couldn't be, or what the broker keeps. */
export type IdeasState = {
    readonly kind: 'unread';
} | {
    readonly kind: 'failed';
    readonly detail: string;
} | {
    readonly kind: 'read';
    /** Whether ideas asked for now are still being thought of. */
    readonly suggesting: boolean;
};
/** Where an idea was answered, as far as the app still has it. */
export interface IdeaAnswer {
    /** The answer, while a chat has it. */
    readonly message: {
        readonly id: string;
        readonly chatId: string;
    } | null;
    /** The record of the run that gave it, by its id in Activity. */
    readonly record: string | null;
    /** Whether the app is still being sent what its chats hold: what isn't here may come. */
    readonly loading: boolean;
}
export interface IdeasPort {
    current(): IdeasState;
    /** Where the idea `id` was answered; none for one that wasn't, or whose run Hatchling doesn't name. */
    answer(id: string): IdeaAnswer | null;
    /** Ask for ideas now, from what Hatchling can read about the owner. */
    suggestNow(): Promise<CommandResult>;
    /** The owner opened the page: read it again, since Hatchling changes it without the app being told. */
    opened(): Promise<void>;
}
