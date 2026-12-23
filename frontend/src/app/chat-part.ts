/** How many of a chat's messages are drawn as it opens, and how many more each time the owner nears either end of them. */
export const PART = 40;
/** The most of them that a page drawn anew keeps. */
export const MOST = 4 * PART;
interface Named {
    readonly id: string;
}
/** The first message drawn, and the last one: none while the chat is drawn to its end, whatever is said in it. And where they were. */
interface Ends {
    readonly first: string;
    readonly last?: string | undefined;
    readonly from: number;
    readonly to: number;
}
/** The part to draw, and how many messages come before and after it. */
export interface Part<T> {
    readonly earlier: number;
    readonly drawn: readonly T[];
    readonly later: number;
}
/** Where the owner is in a chat: at its end, or else at the message at the top of what they see. None at the chat's very top. */
export interface Sight {
    readonly isAtEnd: boolean;
    readonly top: string | null;
}
/**
 * Which part of each chat is drawn: its latest messages, or those around where the owner reads (#1407). A page is drawn
 * anew at each change, so what one costs mustn't grow with how long the owner and the agent have talked. As the owner
 * scrolls, more is added to the chat that's there and nothing is taken away: what they select, drag or have the
 * keyboard on stays. What's far from them goes the next time the page is drawn anew.
 */
export class ChatParts {
    readonly #ends = new Map<string, Ends>();
    constructor(private readonly sight: (chatId: string) => Sight) { }
    /** The part of `messages`, all those of the chat, to draw a page with. */
    of<T extends Named>(chatId: string, messages: readonly T[]): Part<T> {
        const all = messages.length;
        const { from, to } = this.#kept(chatId, messages);
        const { isAtEnd, top } = this.sight(chatId);
        // At its end it isn't cut at each new message: only once it's well past what a tall window shows.
        if (isAtEnd && to === all && to - from > 3 * PART)
            return this.#draw(chatId, messages, all - PART, all);
        if (isAtEnd || to - from <= MOST)
            return this.#draw(chatId, messages, from, to);
        const seen = messages.findIndex(message => message.id === top);
        // What's at the top may be no message: one that waits to be sent, which is past them all.
        const at = top === null ? from : seen === -1 ? to : seen;
        const start = Math.max(from, Math.min(at, to) - (MOST - PART) / 2);
        return this.#draw(chatId, messages, start, Math.min(to, start + MOST));
    }
    /** The next messages past what's drawn of the chat, to add to it: none when there are none, or when it's about to be drawn anew. */
    more<T extends Named>(chatId: string, messages: readonly T[], way: 'earlier' | 'later'): Part<T> | null {
        const ends = this.#ends.get(chatId);
        const from = messages.findIndex(message => message.id === ends?.first);
        const last = ends?.last === undefined ? messages.length - 1 : messages.findIndex(message => message.id === ends.last);
        if (from === -1 || last < from)
            return null;
        const to = last + 1;
        const [start, end] = way === 'earlier' ? [Math.max(0, from - PART), from] : [to, Math.min(messages.length, to + PART)];
        if (start === end)
            return null;
        this.#draw(chatId, messages, Math.min(from, start), Math.max(to, end));
        return { earlier: start, drawn: messages.slice(start, end), later: messages.length - end };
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
    /** What was drawn, as far as the chat still has it: with an end of it gone, as many from where it was. */
    #kept(chatId: string, messages: readonly Named[]): {
        readonly from: number;
        readonly to: number;
    } {
        const all = messages.length;
        const latest = Math.max(0, all - PART);
        const ends = this.#ends.get(chatId);
        if (ends === undefined)
            return { from: latest, to: all };
        const first = messages.findIndex(message => message.id === ends.first);
        const from = first === -1 ? Math.min(ends.from, latest) : first;
        const last = ends.last === undefined ? all - 1 : messages.findIndex(message => message.id === ends.last);
        const to = last === -1 ? Math.min(all, from + ends.to - ends.from) : last + 1;
        return to > from ? { from, to } : { from: latest, to: all };
    }
    #draw<T extends Named>(chatId: string, messages: readonly T[], from: number, to: number): Part<T> {
        const [first, last] = [messages[from], messages[to - 1]];
        if (first)
            this.#ends.set(chatId, { first: first.id, last: to < messages.length ? last?.id : undefined, from, to });
        else
            this.#ends.delete(chatId);
        return { earlier: from, drawn: messages.slice(from, to), later: messages.length - to };
    }
}
