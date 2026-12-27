// The owner's side chats (WO-078), as the broker keeps them: their list, read
// each time the connection opens and whenever the broker says it changed, and
// opening, renaming and deleting one. Nothing here decides what's there: a
// chat is shown while the broker lists it, and a refusal is in its words.
import type { CommandResult } from '../../protocol/models.js';
import { HIDDEN_TASK } from '../../session/attention.js';
import type { AnswersHere, ChatSharing, GoneChat, SideChatList } from '../../session/side-chats.js';
import type { LiveClient, Refusal, Reply } from './client.js';
import type { SideChatOp, SideChatView } from './protocol/generated.js';
import { describeWhen } from './schedules.js';
/** What a side chat shares, by the broker's word for it: a word this app doesn't know is a chat kept separate (WO-082). */
function sharingOf(said: string): ChatSharing {
    return said === 'shared' ? 'shared' : 'separate';
}
/** What setting it is answered. */
const SET: Readonly<Record<ChatSharing, string>> = {
    shared: 'This chat is shared now, and the agent starts afresh in it. What was kept in it before stays in it.',
    separate: 'This chat is separate now, from your next message.',
};
/** How the broker's ids of side chats start: no other id can be one. */
const PREFIX = 'chat-';
const UNEXPECTED = 'Hatchling answered with something else, so this isn’t confirmed.';
const NOT_DONE: Readonly<Record<Refusal, string>> = {
    not_connected: 'Hatchling is not connected to its broker, so nothing changed.',
    bad_request: 'Hatchling could not read that, so nothing changed.',
    unavailable: 'Hatchling can’t do that right now, so nothing changed.',
    not_granted: 'This connection may not open, change or delete chats.',
};
const NOT_READ = 'Hatchling couldn’t read your side chats.';
export class LiveSideChats {
    readonly #client: LiveClient;
    readonly #changed: () => void;
    readonly #nextId: () => string;
    /** Lets go of what was said in the chats that aren't there: of every one, as the list was read, or of `only` the one that was deleted here. */
    readonly #letGo: (only?: string) => void;
    #chats: readonly SideChatView[] = [];
    #list: SideChatList = { kind: 'unread' };
    #gone: GoneChat[] = [];
    /** Those the owner asked to delete here, but for the ones it was answered of: whether the answer may still come. */
    readonly #deleting = new Map<string, boolean>();
    /** Those that went from the list while that answer was waited for. */
    #unsaid: readonly SideChatView[] = [];
    #ready = false;
    /** Whether it was answered on this connection. */
    #fresh = false;
    #reading: Promise<void> | null = null;
    /** What's being read may be of before a change: read again, and then only that counts. */
    #again = false;
    constructor(client: LiveClient, changed: () => void, nextId: () => string, letGo: (only?: string) => void) {
        this.#client = client;
        this.#changed = changed;
        this.#nextId = nextId;
        this.#letGo = letGo;
        client.subscribe(() => this.#watch());
    }
    list(): SideChatList {
        return this.#list;
    }
    /** Whether the broker said which there are, or that it can't, since the app connected. */
    fresh(): boolean {
        return this.#fresh;
    }
    /** Them, the one opened last first. */
    chats(): readonly SideChatView[] {
        return this.#chats.toReversed();
    }
    has(chatId: string): boolean {
        return this.#chats.some(chat => chat.chat_id === chatId);
    }
    /** Whether `chatId` may be one of them: it's listed, or the list isn't known and it could be on it. */
    mayHave(chatId: string): boolean {
        return this.has(chatId) || (chatId.startsWith(PREFIX) && (this.#list.kind === 'unread' || this.#list.kind === 'failed'));
    }
    gone(): readonly GoneChat[] {
        const gone = this.#gone;
        this.#gone = [];
        return gone;
    }
    /** Reads the list. Asked while it's being read, it's read once more, however often it was asked. */
    refresh(): Promise<void> {
        if (this.#reading !== null) {
            this.#again = true;
            return this.#reading;
        }
        const read = async (): Promise<void> => {
            do {
                this.#again = false;
                const reply = await this.#ask({ op: 'list' });
                if (!this.#again)
                    this.#read(reply);
            } while (this.#again);
            // At once: asked for from here on, it's read anew.
            this.#reading = null;
        };
        this.#reading = read();
        return this.#reading;
    }
    async open(title: string, memory: ChatSharing = 'shared'): Promise<CommandResult> {
        const reply = await this.#ask({ op: 'open', title, memory });
        return this.#answer(reply, outcome => {
            if (outcome.result !== 'opened')
                return undefined;
            const { chat } = outcome;
            this.#know([...this.#chats.filter(other => other.chat_id !== chat.chat_id), chat]);
            this.#changed();
            return { ok: true, message: 'Side chat opened.', id: chat.chat_id };
        });
    }
    /** The schedules that answer in the side chat `chatId`: null when it isn't listed, or they couldn't be read. */
    schedules(chatId: string): readonly AnswersHere[] | null {
        const its = this.#chats.find(chat => chat.chat_id === chatId)?.schedules;
        return its?.map(({ id, called, when }) => ({ id, called: called ?? HIDDEN_TASK, when: describeWhen(when) })) ?? null;
    }
    /** What the side chat `chatId` shares, when it's listed. */
    sharing(chatId: string): ChatSharing | null {
        const chat = this.#chats.find(other => other.chat_id === chatId);
        return chat === undefined ? null : sharingOf(chat.memory);
    }
    /** Sets what a chat shares: what the broker says it is now, not what was asked. */
    async share(chatId: string, memory: ChatSharing): Promise<CommandResult> {
        const reply = await this.#ask({ op: 'set_memory', chat_id: chatId, memory });
        return this.#answer(reply, outcome => {
            if (outcome.result !== 'memory_set')
                return undefined;
            const { chat } = outcome;
            this.#know(this.#chats.map(other => other.chat_id === chat.chat_id ? chat : other));
            this.#changed();
            return { ok: true, message: SET[sharingOf(chat.memory)], id: chat.chat_id };
        });
    }
    async rename(chatId: string, title: string): Promise<CommandResult> {
        const reply = await this.#ask({ op: 'rename', chat_id: chatId, title });
        return this.#answer(reply, outcome => {
            if (outcome.result !== 'renamed')
                return undefined;
            const { chat } = outcome;
            this.#know(this.#chats.map(other => other.chat_id === chat.chat_id ? chat : other));
            this.#changed();
            return { ok: true, message: 'Chat renamed.', id: chat.chat_id };
        });
    }
    /** Deletes one, and with it the schedules that `cancel` names. */
    async delete(chatId: string, cancel: readonly string[] = []): Promise<CommandResult> {
        this.#deleting.set(chatId, true);
        const reply = await this.#ask({ op: 'delete', chat_id: chatId, ...(cancel.length > 0 ? { cancel } : {}) });
        this.#deleting.delete(chatId);
        const unsaid = this.#unsaid.find(chat => chat.chat_id === chatId);
        this.#unsaid = this.#unsaid.filter(chat => chat !== unsaid);
        const result = this.#answer(reply, outcome => {
            if (outcome.result !== 'deleted')
                return undefined;
            // The owner did it here, so it isn't told to them.
            this.#know(this.#chats.filter(other => other.chat_id !== chatId));
            this.#letGo(chatId);
            this.#changed();
            return { ok: true, message: 'Side chat deleted.' };
        });
        const isLost = reply.kind === 'unknown';
        if (!result.ok && unsaid !== undefined) {
            this.#gone.push({ id: chatId, title: unsaid.title, isOwn: isLost });
            this.#changed();
        }
        else if (isLost)
            this.#deleting.set(chatId, false);
        return result;
    }
    #ask(op: SideChatOp): Promise<Reply> {
        return this.#client.request(this.#nextId(), { action: 'manage_chats', op });
    }
    /** What `reply` says of a change, `done` reading the outcome it should have. */
    #answer(reply: Reply, done: (outcome: ChatsOutcome) => CommandResult | undefined): CommandResult {
        if (reply.kind !== 'answered')
            return { ok: false, message: reply.detail };
        if (reply.result.result === 'refused')
            return { ok: false, message: NOT_DONE[reply.result.reason] };
        if (reply.result.result !== 'chats')
            return { ok: false, message: UNEXPECTED };
        const { outcome } = reply.result;
        if (outcome.result !== 'refused') {
            // A list that's on its way may be of before it.
            this.#again = this.#reading !== null;
            return done(outcome) ?? { ok: false, message: UNEXPECTED };
        }
        // It's gone already, and the list here doesn't say so yet.
        if (outcome.reason === 'unknown')
            void this.refresh();
        return { ok: false, message: outcome.said };
    }
    #read(reply: Reply): void {
        // The connection went: it's read again as the next one opens.
        if (reply.kind !== 'answered')
            return;
        this.#fresh = true;
        const { result } = reply;
        if (result.result === 'chats' && result.outcome.result === 'listed') {
            const { chats } = result.outcome;
            for (const chat of this.#chats.filter(({ chat_id }) => !chats.some(other => other.chat_id === chat_id))) {
                const mayBeAnswered = this.#deleting.get(chat.chat_id);
                if (mayBeAnswered === true)
                    this.#unsaid = [...this.#unsaid, chat];
                else
                    this.#gone.push({ id: chat.chat_id, title: chat.title, isOwn: mayBeAnswered === false });
            }
            // What was asked for on a connection before this one was done, or never got there.
            for (const [chatId, mayBeAnswered] of this.#deleting)
                if (!mayBeAnswered)
                    this.#deleting.delete(chatId);
            this.#list = { kind: 'read' };
            this.#know(chats);
            this.#letGo();
            this.#changed();
            return;
        }
        if (result.result === 'refused' && result.reason === 'not_granted')
            this.#list = { kind: 'none', why: '' };
        else if (result.result === 'chats' && result.outcome.result === 'refused')
            this.#list = { kind: result.outcome.reason === 'off' ? 'none' : 'failed', why: result.outcome.said };
        else
            this.#list = { kind: 'failed', why: NOT_READ };
        this.#changed();
    }
    /** These are the chats the app knows now. Another device may have opened one that isn't among them, till the list is read again: nothing of that is let go of here. */
    #know(chats: readonly SideChatView[]): void {
        this.#chats = chats;
    }
    /** Read it each time the connection opens: what changed meanwhile isn't said. */
    #watch(): void {
        const ready = this.#client.connection().kind === 'ready';
        if (ready && !this.#ready) {
            this.#fresh = false;
            void this.refresh();
        }
        this.#ready = ready;
    }
}
type ChatsOutcome = Extract<Extract<Reply, {
    kind: 'answered';
}>['result'], {
    result: 'chats';
}>['outcome'];
