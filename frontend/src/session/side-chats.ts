// The owner's side chats, connected to Hatchling (WO-078): what's known of
// their list, what the agent does in each, and the chat a message waits for.
// Opening, naming and deleting one are Commands, as in the demo. What one
// shares (WO-082) is only here: the demo's chats have no such thing, and no
// port, as one thing goes on there at a time.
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
/** What a side chat shares: what Hatchling remembers for all chats, or nothing from outside it (WO-082). */
export type ChatSharing = 'shared' | 'separate';
/** What the chats that share have between them, as a separate chat may use it (#1494): what's remembered for all of them, and what the owner wrote in each. No chat has this id. */
export const SHARED_CHATS = 'shared';
/** `names` in a sentence, `most` of them by name and how many more there are. */
export function inWords(names: readonly string[], most = 3): string {
    const said = names.length > most ? [...names.slice(0, most), `${names.length - most} more`] : names;
    return said.length < 2 ? said.join('') : `${said.slice(0, -1).join(', ')} and ${said.slice(-1).join('')}`;
}
/** A schedule that answers in a side chat (#1494): what it's called, and when it runs, in words. */
export interface AnswersHere {
    readonly id: string;
    readonly called: string;
    readonly when: string;
}
/** A run, or a message waiting for one, that went on as the connection to Hatchling ended, with nothing heard of it since. */
export interface MissedRun {
    /** The chat whose run the message waited for: null of a run. */
    readonly waitedFor: string | null;
    /** Not connected; connected again, with what Hatchling said meanwhile still coming in; or all of that is in, and no end of it was among it. */
    readonly at: 'away' | 'catching up' | 'back';
}
export interface SideChatsPort {
    /** What the side chat `chatId` shares: null of the main chat, which always does, and of one that isn't listed. */
    sharing(chatId: string): ChatSharing | null;
    /** Opens one, `memory` being what it shares from its first message on. */
    open(title: string, memory: ChatSharing): Promise<CommandResult>;
    /** Sets what the side chat `chatId` shares, and what else one kept separate may use: a run going in it is stopped. */
    share(chatId: string, memory: ChatSharing, uses?: readonly string[]): Promise<CommandResult>;
    /** Whether the answer to the last `share` of the side chat `chatId` was lost, and the list wasn't read again since: it may have been done. */
    isUnsure(chatId: string): boolean;
    /** What else the side chat `chatId` may use (#1494): chats by their ids, and `SHARED_CHATS`. None of the main chat, and of one that shares. */
    uses(chatId: string): readonly string[];
    /** The side chats that may use `chatId`, a chat or `SHARED_CHATS`, by their ids. */
    usedBy(chatId: string): readonly string[];
    /** Whether the side chat `chatId` ever used another: what it remembers may be from there. */
    usedOthers(chatId: string): boolean;
    /** What a chat, or `SHARED_CHATS`, is called in a sentence: one that isn't there any more, as that. */
    called(chatId: string): string;
    /** The schedules that answer in the side chat `chatId`, as the list was last read: null when that isn't known. */
    schedules(chatId: string): readonly AnswersHere[] | null;
    /** Deletes the side chat `chatId`, and cancels those of its schedules that `cancel` names. Any other stays, and brings the chat back as it next answers. */
    remove(chatId: string, cancel: readonly string[]): Promise<CommandResult>;
    list(): SideChatList;
    /** Reads the list again. */
    refresh(): Promise<void>;
    /** Whether `chatId` may be one of them: it's listed, or the list isn't known and it could be on it. */
    mayHave(chatId: string): boolean;
    /** What the agent does in the chat `chatId`, the main one or another. */
    turn(chatId: string): TurnState;
    /** The chat whose run a message in `chatId` waits for, as one run goes at a time: none while it waits for no other. */
    waitsFor(chatId: string): string | null;
    /** What went on in the chat `chatId` as the connection ended, and can't be seen from here: null when there's no such thing. */
    missed(chatId: string): MissedRun | null;
    /** Stops the run of the chat `chatId`, and no other. */
    stop(chatId: string): Promise<CommandResult>;
    /** Those that went since this was last asked, each said once: not one whose delete was answered here. */
    gone(): readonly GoneChat[];
}
