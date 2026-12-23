// A new conversation, started by the owner (WO-026). The app's header sends
// it straight to the broker, which gives the agent nothing said before it.
// It is never a Command, so automation can't start one: what the agent is
// given is the owner's to reset.
import type { CommandResult, DeepReadonly, Message } from '../protocol/models.js';
/** How the broker's notice of a new conversation starts: what came before it isn't carried on from. */
export const NEW_CONVERSATION = 'New conversation.';
/** A press of New, and Hatchling's answer to that very request, once it's here. */
export interface NewAsked {
    answer: CommandResult | null;
}
/** The conversation a message is written for, fixed as Send is pressed: the open one, or the one that the New pressed before it makes (`asked`). `starts` are the notices of one the chat showed by then, or as New was pressed. */
export interface WrittenFor {
    readonly starts: ReadonlySet<string>;
    readonly asked: NewAsked | null;
}
/** How many of `now` aren't among `starts`. */
const startsSince = (starts: ReadonlySet<string>, now: ReadonlySet<string>): number => [...now].filter(start => !starts.has(start)).length;
/** What may become of a message that waited: it goes, it waits until what was missed is in, or it's back in its box, and why. */
export type Fit = 'goes' | 'waits' | {
    readonly why: string;
};
/**
 * The one rule for a message that waited, with files or without. Written for
 * the open conversation, it goes if none has started since. Written for the one
 * New makes, it goes if that was answered "started" and exactly one has started
 * since New was pressed. Else, and when that isn't known, it's back in its box.
 *
 * Two races stay, as neither a start nor a message says to the broker which
 * conversation it means: another device's start is taken for ours while ours,
 * answered "started", hasn't shown; and one from another device that hasn't
 * shown here as the message goes gets the message.
 *
 * `isAllIn`: whether all that was kept is here: null while it's on its way.
 */
function fitOf({ starts, asked }: WrittenFor, now: ReadonlySet<string>, isAllIn: boolean | null): Fit {
    if (asked?.answer?.ok === false)
        return { why: `the new conversation it was for isn’t confirmed. ${asked.answer.message}` };
    if (isAllIn !== true)
        return isAllIn === null ? 'waits' : { why: 'it isn’t known which conversation is open now.' };
    const since = startsSince(starts, now);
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
    /** The last New pressed in each chat. */
    readonly #asked = new Map<string, WrittenFor & {
        readonly asked: NewAsked;
    }>();
    constructor(messages: () => readonly DeepReadonly<Message>[], isAllIn: () => boolean | null) {
        this.#messages = messages;
        this.#isAllIn = isAllIn;
    }
    /** New is pressed in the chat: what's sent from now on is for the one it makes. Its answer is put in what's returned. */
    ask(chatId: string): NewAsked {
        const asked: NewAsked = { answer: null };
        this.#asked.set(chatId, { starts: this.#starts(chatId), asked });
        return asked;
    }
    /** What a message sent now is written for: the one New makes, till it's answered and shown, or refused. */
    writtenFor(chatId: string): WrittenFor {
        const last = this.#asked.get(chatId);
        const starts = this.#starts(chatId);
        const isOpen = last === undefined || last.asked.answer?.ok === false || (last.asked.answer !== null && startsSince(last.starts, starts) > 0);
        return isOpen ? { starts, asked: null } : last;
    }
    /** Whether a message written for `written` that waited is sent now. */
    fit(chatId: string, written: WrittenFor): Fit {
        return fitOf(written, this.#starts(chatId), this.#isAllIn());
    }
    #starts(chatId: string): ReadonlySet<string> {
        return new Set(this.#messages().filter(message => message.chatId === chatId && message.kind === 'notice' && message.text.startsWith(NEW_CONVERSATION)).map(message => message.id));
    }
}
export interface ConversationPort {
    /** Start a new conversation in `chatId`: for the idea `idea` on the Ideas page, when the owner started one. */
    start(chatId: string, idea?: string): Promise<CommandResult>;
}
