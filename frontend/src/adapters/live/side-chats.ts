// The owner's side chats (WO-078), as the broker keeps them: their list, read
// each time the connection opens and whenever the broker says it changed, and
// opening, renaming and deleting one. Nothing here decides what's there: a
// chat is shown while the broker lists it, and a refusal is in its words.
import type { CommandResult } from '../../protocol/models.js';
import type { GoneChat, SideChatList } from '../../session/side-chats.js';
import type { LiveClient, Refusal, Reply } from './client.js';
import type { SideChatOp, SideChatView } from './protocol/generated.js';
/** How the broker's ids of side chats start: no other id can be one. */
const PREFIX = 'chat-';
const UNEXPECTED = 'Hatchling answered with something else, so this isn’t confirmed.';
const NOT_DONE: Readonly<Record<Refusal, string>> = {
    not_connected: 'Hatchling is not connected to its broker, so nothing changed.',
    bad_request: 'Hatchling could not read that, so nothing changed.',
    unavailable: 'Hatchling can’t do that right now, so nothing changed.',
    not_granted: 'This connection may not open, rename or delete chats.',
};
const NOT_READ = 'Hatchling couldn’t read your side chats.';
export class LiveSideChats {
    readonly #client: LiveClient;
    readonly #changed: () => void;
    readonly #nextId: () => string;
    /** Told each time it's known anew which chats there are. */
    readonly #listed: () => void;
    #chats: readonly SideChatView[] = [];
    #list: SideChatList = { kind: 'unread' };
    #gone: GoneChat[] = [];
    #ready = false;
    /** Whether it was answered on this connection. */
    #fresh = false;
    #reading: Promise<void> | null = null;
    /** What's being read may be of before a change: read again, and then only that counts. */
    #again = false;
    constructor(client: LiveClient, changed: () => void, nextId: () => string, listed: () => void) {
        this.#client = client;
        this.#changed = changed;
        this.#nextId = nextId;
        this.#listed = listed;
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
    async open(title: string): Promise<CommandResult> {
        const reply = await this.#ask({ op: 'open', title });
        return this.#answer(reply, outcome => {
            if (outcome.result !== 'opened')
                return undefined;
            const { chat } = outcome;
            this.#know([...this.#chats.filter(other => other.chat_id !== chat.chat_id), chat]);
            return { ok: true, message: 'Side chat opened.', id: chat.chat_id };
        });
    }
    async rename(chatId: string, title: string): Promise<CommandResult> {
        const reply = await this.#ask({ op: 'rename', chat_id: chatId, title });
        return this.#answer(reply, outcome => {
            if (outcome.result !== 'renamed')
                return undefined;
            const { chat } = outcome;
            this.#know(this.#chats.map(other => other.chat_id === chat.chat_id ? chat : other));
            return { ok: true, message: 'Chat renamed.', id: chat.chat_id };
        });
    }
    async delete(chatId: string): Promise<CommandResult> {
        const reply = await this.#ask({ op: 'delete', chat_id: chatId });
        return this.#answer(reply, outcome => {
            if (outcome.result !== 'deleted')
                return undefined;
            // The owner did it here, so it isn't told to them.
            this.#know(this.#chats.filter(other => other.chat_id !== chatId));
            return { ok: true, message: 'Side chat deleted.' };
        });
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
            this.#gone.push(...this.#chats.filter(({ chat_id }) => !chats.some(chat => chat.chat_id === chat_id)).map(({ chat_id, title }) => ({ id: chat_id, title })));
            this.#list = { kind: 'read' };
            this.#know(chats);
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
    /** These are the chats there are now. */
    #know(chats: readonly SideChatView[]): void {
        this.#chats = chats;
        this.#listed();
        this.#changed();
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
