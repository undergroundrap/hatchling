/** How many of a chat's messages are drawn as it opens, and how many more each time the owner nears either end of them. */
export const PART = 40;
/** The most that are drawn at once. */
export const MOST = 4 * PART;
interface Named {
    readonly id: string;
}
/** The first message drawn, and the last one: none while the chat is drawn to its end, whatever is said in it. */
interface Ends {
    readonly first: string;
    readonly last?: string | undefined;
}
/** The part to draw, and how many messages come before and after it. */
export interface Part<T> {
    readonly earlier: number;
    readonly drawn: readonly T[];
    readonly later: number;
}
/**
 * Which part of each chat is drawn: its latest messages, or those around where the owner reads (#1407). A page is drawn
 * anew at each change, so what one costs mustn't grow with how long the owner and the agent have talked.
 */
export class ChatParts {
    readonly #ends = new Map<string, Ends>();
    /** `isAtEnd` tells whether the owner left the chat at its end, where what's far above it isn't looked at. */
    constructor(private readonly isAtEnd: (chatId: string) => boolean) { }
    /** The part of `messages`, all those of the chat, to draw. */
    of<T extends Named>(chatId: string, messages: readonly T[]): Part<T> {
        const latest = Math.max(0, messages.length - PART);
        const ends = this.#ends.get(chatId);
        const from = messages.findIndex(message => message.id === ends?.first);
        const last = ends?.last === undefined ? messages.length - 1 : messages.findIndex(message => message.id === ends.last);
        // At its end the part is cut again, but not at each new message: only once it's well past what a tall window shows.
        const isLong = ends?.last === undefined && last + 1 - from > 3 * PART && this.isAtEnd(chatId);
        return from === -1 || last < from || isLong ? this.#draw(chatId, messages, latest, messages.length) : this.#draw(chatId, messages, from, last + 1);
    }
    /** The owner nears the first message drawn. */
    earlier(chatId: string, messages: readonly Named[]): void {
        const { earlier, drawn } = this.of(chatId, messages);
        const from = Math.max(0, earlier - PART);
        this.#draw(chatId, messages, from, Math.min(earlier + drawn.length, from + MOST));
    }
    /** The owner nears the last message drawn, which isn't the chat's. */
    later(chatId: string, messages: readonly Named[]): void {
        const { earlier, drawn } = this.of(chatId, messages);
        const to = Math.min(messages.length, earlier + drawn.length + PART);
        this.#draw(chatId, messages, Math.max(earlier, to - MOST), to);
    }
    /** At its end, a window that shows all that's drawn may have more, but never as much as is cut again. */
    canFill(chatId: string, messages: readonly Named[]): boolean {
        const { earlier, drawn } = this.of(chatId, messages);
        return earlier > 0 && drawn.length <= 2 * PART;
    }
    /** Has the message `id` drawn, with some before and after it. Returns whether the chat has it. */
    reach(chatId: string, messages: readonly Named[], id: string): boolean {
        const at = messages.findIndex(message => message.id === id);
        if (at !== -1)
            this.#draw(chatId, messages, Math.max(0, at - PART / 2), Math.min(messages.length, at + PART / 2));
        return at !== -1;
    }
    /** The owner goes to the end of the chat, wherever they were. */
    latest(chatId: string): void {
        this.#ends.delete(chatId);
    }
    #draw<T extends Named>(chatId: string, messages: readonly T[], from: number, to: number): Part<T> {
        const [first, last] = [messages[from], messages[to - 1]];
        if (first)
            this.#ends.set(chatId, { first: first.id, last: to < messages.length ? last?.id : undefined });
        else
            this.#ends.delete(chatId);
        return { earlier: from, drawn: messages.slice(from, to), later: messages.length - to };
    }
}
