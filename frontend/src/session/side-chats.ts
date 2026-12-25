// The owner's side chats, connected to Hatchling (WO-078): what's known of
// their list, what the agent does in each, and the chat a message waits for.
// Opening, naming and deleting one are Commands, as in the demo. The demo has
// no port: there, one thing goes on at a time.
import type { CommandResult, TurnState } from '../protocol/models.js';
/**
 * What's known of the list: not read yet; read; that there can be none here,
 * and why (empty when it's this connection that may have none, which is said
 * nowhere); or that it couldn't be read, and why. What was read before stays.
 */
export type SideChatList = {
    readonly kind: 'unread' | 'read';
} | {
    readonly kind: 'none' | 'failed';
    readonly why: string;
};
/** A side chat that isn't there any more, by what it was called. */
export interface GoneChat {
    readonly id: string;
    readonly title: string;
    /** The owner asked for it here, and the answer was lost with the connection. Any other was deleted on another device. */
    readonly isOwn: boolean;
}
/** What the chat `chatId` is called in a sentence: `chats` are those known, by their titles. */
export function calledChat(chats: readonly {
    readonly id: string;
    readonly title: string;
}[], chatId: string): string {
    if (chatId === 'main')
        return 'the main chat';
    const title = chats.find(chat => chat.id === chatId)?.title;
    return title === undefined ? 'a side chat' : `“${title}”`;
}
export interface SideChatsPort {
    list(): SideChatList;
    /** Reads the list again. */
    refresh(): Promise<void>;
    /** Whether `chatId` may be one of them: it's listed, or the list isn't known and it could be on it. */
    mayHave(chatId: string): boolean;
    /** What the agent does in the chat `chatId`, the main one or another. */
    turn(chatId: string): TurnState;
    /** The chat whose run a message in `chatId` waits for, as one run goes at a time: none while it waits for no other. */
    waitsFor(chatId: string): string | null;
    /** Stops the run of the chat `chatId`, and no other. */
    stop(chatId: string): Promise<CommandResult>;
    /** Those that went since this was last asked, each said once: not one whose delete was answered here. */
    gone(): readonly GoneChat[];
}
