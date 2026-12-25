// A new conversation, started by the owner (WO-026). The app's header sends
// it straight to the broker, which gives the agent nothing said before it.
// It is never a Command, so automation can't start one: what the agent is
// given is the owner's to reset.
import type { CommandResult, DeepReadonly, Message } from '../protocol/models.js';
import type { ChatSharing } from './side-chats.js';
/** How the broker's notice of a new conversation starts: what came before it isn't carried on from. */
export const NEW_CONVERSATION = 'New conversation.';
/** How the broker's line starts in a chat that shares again, after it was separate (WO-082): what came before it is only for the owner to read. */
export const STARTS_AFRESH = 'The agent starts afresh here.';
/** A press of New, and Hatchling's answer to that very request, once it's here. */
export interface NewAsked {
    answer: CommandResult | null;
}
/** The conversation a message is written for, fixed as Send is pressed: the open one, or the one that the New pressed before it makes (`asked`). `starts` are the notices of one the chat showed by then, or as New was pressed: null before the app first had all that was kept, whose starts are history, and none that came since. */
export interface WrittenFor {
    readonly starts: ReadonlySet<string> | null;
    readonly asked: NewAsked | null;
    /** What the side chat was shown to share then (WO-082). */
    readonly shares?: ChatSharing | null;
}
/** What may become of a message that waited: it goes, it waits until what was missed is in, or it's back in its box, and why. */
export type Fit = 'goes' | 'waits' | {
    readonly why: string;
};
/**
 * The one rule for a message that waited for a choice of a model, or that was
 * sent with files or while one held it up. No other message is looked at.
 * Written for the open conversation, it goes if none has started since (`since`,
 * how many have). Written for the one New makes, it goes if that was answered
 * "started" and exactly one has started since New was pressed. Else, and when
 * that isn't known, it's back in its box.
 *
 * Three races stay, as neither a start nor a message says to the broker which
 * conversation it means (#1445). Another start is taken for the one New made,
 * which hasn't shown. One from another device that hasn't shown as the message
 * goes gets the message. And so does one of your own: New pressed twice, the
 * first started and not shown yet, the second refused, then the message sent.
 *
 * `isAllIn`: whether all that was kept is here: null while it's on its way.
 */
function fitOf({ asked }: WrittenFor, since: number, isAllIn: boolean | null): Fit {
    if (asked?.answer?.ok === false)
        return { why: `the new conversation it was for isn’t confirmed. ${asked.answer.message}` };
    if (isAllIn !== true)
        return isAllIn === null ? 'waits' : { why: 'it isn’t known which conversation is open now.' };
    if (asked === null)
        return since === 0 ? 'goes' : { why: 'the chat may be in another conversation now than when you sent it.' };
    if (asked.answer === null)
        return { why: 'Hatchling hasn’t said yet that the new conversation it was for has started.' };
    if (since === 0)
        return { why: 'the new conversation it was for doesn’t show in the chat yet.' };
    return since === 1 ? 'goes' : { why: 'more than one new conversation has started since, so it isn’t clear which one it was for.' };
}
/** Which conversation what's sent in each chat is for. */
export class Conversations {
    readonly #messages: () => readonly DeepReadonly<Message>[];
    readonly #isAllIn: () => boolean | null;
    /** The starts there were once the app first had all that was kept. */
    #history: ReadonlySet<string> | null = null;
    /** The last New pressed in each chat. */
    readonly #asked = new Map<string, WrittenFor & {
        readonly asked: NewAsked;
    }>();
    constructor(messages: () => readonly DeepReadonly<Message>[], isAllIn: () => boolean | null) {
        this.#messages = messages;
        this.#isAllIn = isAllIn;
        this.heard();
    }
    /** The app heard something: before anything after it is, what's history is known. */
    heard(): void {
        if (this.#history === null && this.#isAllIn() === true)
            this.#history = this.#starts();
    }
    /** New is pressed in the chat: what's sent from now on is for the one it makes. Its answer is put in what's returned. */
    ask(chatId: string): NewAsked {
        const asked: NewAsked = { answer: null };
        this.#asked.set(chatId, { starts: this.#shown(chatId), asked });
        return asked;
    }
    /** What a message sent now is written for: the one New makes, till it's answered and shown, or refused. */
    writtenFor(chatId: string): WrittenFor {
        const last = this.#asked.get(chatId);
        const isOpen = last === undefined || last.asked.answer?.ok === false || (last.asked.answer !== null && this.#since(chatId, last) > 0);
        return isOpen ? { starts: this.#shown(chatId), asked: null } : last;
    }
    /** Whether a message written for `written` that waited is sent now. */
    fit(chatId: string, written: WrittenFor): Fit {
        return fitOf(written, this.#since(chatId, written), this.#isAllIn());
    }
    /** How many have started in the chat since. */
    #since(chatId: string, { starts }: WrittenFor): number {
        const before = starts ?? this.#history;
        return before === null ? 0 : [...this.#starts(chatId)].filter(start => !before.has(start)).length;
    }
    #shown(chatId: string): ReadonlySet<string> | null {
        return this.#history === null ? null : this.#starts(chatId);
    }
    /** The notices of a start in the chat, or in all of them. */
    #starts(chatId: string | null = null): ReadonlySet<string> {
        return new Set(this.#messages().filter(message => (chatId === null || message.chatId === chatId) && message.kind === 'notice' && message.text.startsWith(NEW_CONVERSATION)).map(message => message.id));
    }
}
export interface ConversationPort {
    /** Start a new conversation in `chatId`: for the idea `idea` on the Ideas page, when the owner started one. With `forget`, what they wrote in the last one is deleted for good (WO-081). */
    start(chatId: string, idea?: string, forget?: boolean): Promise<CommandResult>;
}
