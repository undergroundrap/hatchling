// What the owner wrote in earlier conversations, kept sealed so the agent can
// find it again (WO-081), as the Memory page shows it: listed, searched,
// deleted, downloaded and switched off. None of it is ever a Command: only the
// owner's own click on the page does it, so no automation can.
import type { CommandResult } from '../protocol/models.js';
import type { ListView } from './kept-lists.js';
import { calledChat } from './side-chats.js';
/** One message of the owner's, as the page shows it. */
export interface SaidMessage {
    readonly id: string;
    /** The day they sent it, in the page's words. */
    readonly day: string;
    readonly words: string;
    /** Whether it's kept as words that may be somebody else's. */
    readonly isPasted: boolean;
    /** Whether only its start and its end are kept. */
    readonly isCut: boolean;
    /** The chat it was sent in, by the app's id. */
    readonly chatId: string;
}
/** What's said of all of them, whatever was looked for. */
export interface SaidKeeping {
    /** Whether what the owner writes is kept. */
    readonly isOn: boolean;
    /** How many there are; null until they were counted. */
    readonly count: number | null;
    /** The day the oldest there is was sent; null with none. */
    readonly since: string | null;
    /** Whether older ones went, to make room. */
    readonly isFull: boolean;
    /** Whether some may be there that aren't listed: they can't be read, or a deletion of all couldn't take them. */
    readonly isSomeUnread: boolean;
}
/** Those that were found, as far as they were read. */
export interface SaidFound {
    /** The words each of them has: none looked for, it's all of them. */
    readonly find: string;
    readonly count: number;
    readonly messages: readonly SaidMessage[];
    /** Whether there are more to read. */
    readonly hasMore: boolean;
}
/** The messages that stayed when the owner forgot a memory, though they mention it or a part of it. */
export interface SaidAlike {
    readonly count: number;
    /** Those Hatchling named, the newest first: none when it only counted them. */
    readonly messages: readonly SaidMessage[];
}
export interface SaidPort {
    /** How they were last read: `off` when this install keeps none at all. */
    listed(): ListView;
    /** Why they couldn't be, when they couldn't. */
    detail(): string;
    /** What's said of all of them, as last read; null before. */
    keeping(): SaidKeeping | null;
    /** Those last found; null before any were read. */
    found(): SaidFound | null;
    /** The words looked for now: `found` is of others until they're read. */
    wanted(): string;
    /** The owner opened the page that lists them: all of them, read again. */
    opened(): Promise<void>;
    /** The owner left that page: nothing's read again until they're back. */
    left(): void;
    /** For a page that only counts them: read again. */
    measure(): Promise<void>;
    /** The owner asked to try again. */
    retry(): Promise<void>;
    /** Those that have each of these words in them. */
    find(words: string): Promise<void>;
    /** Those after the ones read. */
    more(): Promise<CommandResult>;
    /** Delete one for good. */
    forget(id: string): Promise<CommandResult>;
    /** Delete all of them for good. */
    forgetAll(): Promise<CommandResult>;
    /** Whether what they write is kept: off, what's kept is deleted for good. */
    keep(on: boolean): Promise<CommandResult>;
    /** Put all of them in one file, for the browser to save. */
    download(): Promise<CommandResult>;
    /** Whether that's under way. */
    isDownloading(): boolean;
    /** What stayed when the owner last forgot a memory on this page; null when nothing did. */
    alike(): SaidAlike | null;
}
/** How many messages, in words. */
export const messagesOf = (count: number): string => count === 1 ? '1 message' : `${count} messages`;
/** Where a message was sent, in words: nothing while the main chat is the only one there is, as `chats` has them. */
export function sentIn(chats: Parameters<typeof calledChat>[0], chatId: string): string {
    return chatId === 'main' && !chats.some(chat => chat.id !== 'main') ? '' : `in ${calledChat(chats, chatId)}`;
}
