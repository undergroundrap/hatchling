// Files the owner gives the agent, sent into the inbox of the agent's computer
// (WO-041). A file goes straight to the broker in parts, never as a Command:
// a beginning that says its size, its parts in order, each answered before
// the next, then its end. One file at a time for the whole app; a second
// waits its turn. Up to its end, a file that didn't arrive wasn't put; after
// its end, a file whose answer was lost may have been, and the inbox's list,
// or the file's own word on the stream, says which. It is never sent again
// unasked.
//
// A file that waits for the owner's yes (#1525) is told of by one rule: the app
// says that the agent was given it, wasn't given it, or can't reach it, only
// on the broker's own word, and otherwise that it doesn't know. The broker's
// word is its answer, the file's event on the stream, or the list of those
// that wait, where it was asked for after what was last heard of the file. A
// file is still listed while it's being given or deleted, so one it was said
// to be is undone only by a list of a later connection. No answer, a list that can't be read and a lost connection are no word: an
// answer sent off with none is `unsure`, with nothing to press, till the
// broker says. What was concluded is kept with the file, never worked out
// again as the page is drawn, and only the broker's next word changes it.
// `tests/unit/live-waiting-table.test.mjs` has it as a table.
import type { Answer, LiveClient, Refusal, Reply } from './client.js';
import type { FileInRefusal, UiAction, UiEventBody } from './protocol/generated.js';
import type { CommandResult } from '../../protocol/models.js';
import type { FileSend, FileWord, GivenFile, InboxPort, InboxState, WaitingFile } from '../../session/inbox.js';
import { isInboxName, isStoppable } from '../../session/inbox.js';
import { MAIN_CHAT, appChat, wireChat } from './chat-id.js';
/** A file the broker put in the inbox, as the stream says. */
export type FileIn = Extract<UiEventBody, {
    kind: 'file_in';
}>;
/** A file that waits for the owner's yes, or no longer does, as the stream says. */
export type FileHeld = Extract<UiEventBody, {
    kind: 'file_held';
}>;
/** The most bytes a file given to the agent may hold: the inbox's bound. */
export const FILE_IN_BYTES = 8 * 1024 * 1024;
/** The most bytes a part carries: the broker's bound. */
const PART_BYTES = 32 * 1024;
/** How long each step but the last is waited for. */
const STEP_WAIT_MS = 60000;
/** How long a message waits for the inbox's list, once connected, before the owner is asked. */
const LIST_WAIT_MS = 10000;
/** How long the end is waited for: the put may wait its turn at the agent's disk. */
const END_WAIT_MS = 26 * 60000;
const NOTHING_PUT = 'Nothing was put.';
const TOO_LARGE = 'This file is larger than Hatchling takes: 8 MB at most.';
const UNEXPECTED = 'Hatchling answered with something else.';
const NOT_ARRIVED = `It didn’t arrive whole. ${NOTHING_PUT}`;
const NOT_CONFIRMED = 'Not confirmed: Hatchling didn’t say whether it was put. The agent’s inbox, in the Library under Given to the agent, lists what it holds.';
const NO_ROOM = 'The agent’s computer isn’t on, so it can’t take a file. If it stays off, `sudo hatchling-broker doctor`, in a terminal, says why.';
/** A sentence of the broker's, ended once. */
function sentence(said: string): string {
    return said.replace(/[.\s]+$/u, '');
}
function capital(said: string): string {
    return said.charAt(0).toUpperCase() + said.slice(1);
}
/** Why the inbox didn't take a file, and whether sending it again could work. */
function refusal(reason: FileInRefusal): readonly [
    string,
    boolean
] {
    switch (reason.refusal) {
        case 'too_large':
            return [TOO_LARGE, false];
        case 'busy':
            return ['Another file is being given to Hatchling. Try again when it’s done.', true];
        case 'no_room':
            return [NO_ROOM, true];
        case 'unknown_upload':
        case 'out_of_step':
            return [NOT_ARRIVED, true];
        case 'refused':
            return [`The agent’s inbox didn’t take it: ${sentence(reason.said)}. ${NOTHING_PUT}`, true];
        case 'unknown':
            return [NOT_CONFIRMED, false];
    }
}
/** Why the API refused a file, before the broker took any of it. */
const REFUSED: Readonly<Record<Refusal, readonly [
    string,
    boolean
]>> = {
    not_granted: ['This connection may not give Hatchling files.', false],
    bad_request: ['Hatchling takes a file only in the main chat.', false],
    unavailable: [`Hatchling couldn’t take the file. ${NOTHING_PUT}`, true],
    not_connected: [`Not connected. ${NOTHING_PUT}`, true],
};
/** `bytes` as base64, a piece at a time. */
export function base64(bytes: Uint8Array): string {
    let text = '';
    for (let at = 0; at < bytes.length; at += 8192)
        text += String.fromCharCode(...bytes.subarray(at, at + 8192));
    return btoa(text);
}
/** What comes of `work`, or `late` when it takes longer than `ms`. */
export function within<T>(work: Promise<T>, ms: number): Promise<T | 'late'> {
    return new Promise((resolve, reject) => {
        const timer = setTimeout(() => resolve('late'), ms);
        void work.then(answer => {
            clearTimeout(timer);
            resolve(answer);
        }, (failed: unknown) => {
            clearTimeout(timer);
            reject(failed);
        });
    });
}
/** A send, as this app keeps it: the file itself until it is let go. */
type Held = FileSend & {
    readonly file: File;
    /** The broker's id for it, once begun: the stream's word of it is by this. */
    readonly uploadId?: string;
};
/** How a step of a send came out: what was answered, or why nothing was. */
type Step = {
    readonly ok: true;
    readonly result: Answer;
} | {
    readonly ok: false;
    /** Not answered in time; never sent, as the app wasn't connected; or sent, and its answer lost with the connection. */
    readonly why: 'late' | 'unsent' | 'lost';
};
/** Before a file's end, why nothing was answered, in the owner's words: nothing was put. */
const UNANSWERED: Readonly<Record<'late' | 'unsent' | 'lost', string>> = {
    late: `Hatchling didn’t answer in time. ${NOTHING_PUT}`,
    unsent: `Not connected. ${NOTHING_PUT}`,
    lost: `The connection was lost. ${NOTHING_PUT}`,
};
/** Why the inbox couldn't be read or a file removed, by the API's refusal. */
const NOT_READ: Readonly<Record<Refusal, string>> = {
    not_granted: 'This connection may not read the agent’s inbox.',
    bad_request: UNEXPECTED,
    unavailable: 'Hatchling couldn’t read the agent’s inbox.',
    not_connected: 'Not connected.',
};
const NOT_REMOVED: Readonly<Record<Refusal, string>> = {
    not_granted: 'This connection may not remove files from the agent’s inbox.',
    bad_request: 'That isn’t a file in the agent’s inbox.',
    unavailable: 'Hatchling couldn’t remove it.',
    not_connected: 'Not connected.',
};
/** Why the owner's answer for a file wasn't taken, by the API's refusal. */
const NOT_ANSWERED: Readonly<Record<Refusal, string>> = {
    not_granted: 'This connection may not answer for files.',
    bad_request: UNEXPECTED,
    unavailable: 'Hatchling couldn’t do that now.',
    not_connected: 'Not connected.',
};
/** Said only on the broker's word that nothing was done, or where nothing was sent. */
const STILL_WAITS = 'The file still waits for your answer, and the agent can’t reach it.';
const NOT_HEARD = 'Not confirmed: Hatchling didn’t say what came of your answer. The Library, under Given to the agent, lists what waits and what the agent has.';
/** Why it wasn't taken, by the broker's: none where it doesn't say what became of the file. */
function notAnswered(reason: Exclude<FileInRefusal, {
    refusal: 'unknown_upload';
}>): string | null {
    switch (reason.refusal) {
        case 'refused':
            return `${capital(sentence(reason.said))}. ${STILL_WAITS}`;
        case 'no_room':
            return `The agent’s computer isn’t on, so it can’t take a file. ${STILL_WAITS}`;
        case 'busy':
            return `Another file is being given to Hatchling. Try again when it’s done. ${STILL_WAITS}`;
        case 'too_large':
        case 'out_of_step':
            return `${UNEXPECTED} ${STILL_WAITS}`;
        case 'unknown':
            return null;
    }
}
/** A file that waits, or did, as kept here. */
interface Waiter {
    /** What's said of it. */
    readonly shown: WaitingFile;
    /** The broker did the yes: the file's own event is still to come. */
    readonly isDone: boolean;
    /** Known by an event alone that the broker told again, or may have: what became of it since is still to come. */
    readonly isRetold: boolean;
    /** The answer it's asked about, by its number: 0 once the broker's word has settled it. */
    readonly asked: number;
    /** Reads of the lists begun before this was known of it. */
    readonly after: number;
    /** The connection its state was said on, by its number. */
    readonly opened: number;
}
/** A file given, as kept here: by the inbox read it was first known before. */
type Kept = GivenFile & {
    /** Reads of the list begun before this file was known. */
    readonly after: number;
    /** The connection that was first said on, by its number. */
    readonly opened: number;
};
/** A list that's read once at a time: asked for while a read is under way, once more after it, however often it was asked. */
class Reading {
    readonly #read: () => Promise<void>;
    #current: Promise<void> | null = null;
    #isAgain = false;
    constructor(read: () => Promise<void>) {
        this.#read = read;
    }
    again(): Promise<void> {
        if (this.#current !== null) {
            this.#isAgain = true;
            return this.#current;
        }
        this.#current = this.#read().finally(() => {
            this.#current = null;
            if (this.#isAgain) {
                this.#isAgain = false;
                void this.again();
            }
        });
        return this.#current;
    }
}
export class LiveInbox implements InboxPort {
    readonly #client: LiveClient;
    readonly #changed: () => void;
    readonly #nextId: () => string;
    readonly #waits: {
        readonly step: number;
        readonly end: number;
        readonly list: number;
    };
    readonly limit = FILE_IN_BYTES;
    /** Asked of what the app hears of the agent: the adapter says how. */
    mayWork: () => boolean = () => false;
    #sends: Held[] = [];
    #serial = 0;
    /** The send under way, begun or about to be: another each time one is, so what comes of one let go of is nothing. */
    #current: {
        readonly id: string;
    } | null = null;
    /** The message that says each file was put, by its send. */
    readonly #placed = new Map<string, string>();
    readonly #given = new Map<string, Kept>();
    /** The files that wait for the owner's yes, or did and never got in, by their message. */
    readonly #waiters = new Map<string, Waiter>();
    /** Those the last list of them held, the oldest first; the read that was, and its connection; how many more it couldn't read; and whether one since came to nothing. */
    #listing: readonly string[] = [];
    #waitingListed = 0;
    #waitingOpened = 0;
    #unread = 0;
    #waitingFailed = false;
    /** The owner's answers sent from here. */
    #answers = 0;
    /** The last yes said, once it's answered. */
    #yes: Promise<unknown> = Promise.resolve();
    #state: InboxState = { kind: 'unread' };
    #ready = false;
    /** Times the connection opened. */
    #opened = 0;
    /** The app has waited long enough for what it missed, or is waiting: how to stop. */
    #hasWaited = false;
    #stopWaiting: () => void = () => undefined;
    /** The files put that no run is told of yet, by the message that says each was, and its chat. */
    readonly #untold = new Map<string, string>();
    readonly #heard = new Set<string>();
    /** The files with a secret the broker keeps nothing back of any more, by the owner's word. */
    readonly #allowed = new Set<string>();
    #fresh = false;
    /** Each list is read by itself: one the broker can't answer for keeps nobody from the other. */
    readonly #inboxList = new Reading(() => this.#readInbox(++this.#reads));
    readonly #waitingList = new Reading(() => this.#readWaiting(++this.#reads));
    /** Reads begun, of either. */
    #reads = 0;
    constructor(client: LiveClient, changed: () => void, nextId: () => string, waits = { step: STEP_WAIT_MS, end: END_WAIT_MS, list: LIST_WAIT_MS }) {
        this.#client = client;
        this.#changed = changed;
        this.#nextId = nextId;
        this.#waits = waits;
        client.subscribe(() => this.#watch());
    }
    takes(chatId: string): boolean {
        return chatId === MAIN_CHAT;
    }
    give(chatId: string, file: File): string {
        const base = { id: `file-send-${++this.#serial}`, chatId, name: file.name, bytes: file.size, file };
        if (!this.takes(chatId))
            this.#sends.push({ ...base, state: 'refused', detail: REFUSED.bad_request[0], retry: false });
        else if (file.size > FILE_IN_BYTES)
            this.#sends.push({ ...base, state: 'refused', detail: TOO_LARGE, retry: false });
        else
            this.#sends.push({ ...base, state: 'waiting' });
        this.#changed();
        this.#pump();
        return base.id;
    }
    takeBack(id: string): File | undefined {
        const held = this.#sends.find(send => send.id === id && isStoppable(send));
        if (held !== undefined)
            this.dismiss(id);
        return held?.file;
    }
    placed(id: string): string | undefined {
        return this.#placed.get(id);
    }
    sends(chatId: string): readonly FileSend[] {
        return this.#sends.filter(send => send.chatId === chatId).map(({ file: _file, uploadId: _uploadId, ...send }) => send);
    }
    retry(id: string): void {
        this.#sends = this.#sends.map(send => send.id === id && send.state === 'refused' && send.retry
            ? { id: send.id, chatId: send.chatId, name: send.name, bytes: send.bytes, file: send.file, state: 'waiting' }
            : send);
        this.#changed();
        this.#pump();
    }
    dismiss(id: string): void {
        this.#sends = this.#sends.filter(send => send.id !== id || (send.state === 'sending' && !isStoppable(send)));
        // The broker lets go of what came of one under way as the next begins, or after a minute.
        if (this.#current?.id === id && !this.#sends.some(send => send.id === id))
            this.#current = null;
        this.#changed();
        this.#pump();
    }
    /**
     * The file a message showed as given. It reads as removed once this app
     * removed it, or once a list read after it was given no longer holds it:
     * so after a reload too.
     */
    given(messageId: string): GivenFile | undefined {
        const kept = this.#given.get(messageId);
        if (kept === undefined)
            return undefined;
        return { name: kept.name, placedAs: kept.placedAs, bytes: kept.bytes, holdsSecret: kept.holdsSecret, ...(this.#allowed.has(messageId) ? { hasYes: true } : {}), removed: kept.removed };
    }
    waiting(): readonly WaitingFile[] {
        const all = [...this.#waiters.values()].map(kept => kept.shown).filter(file => file.state === 'waits');
        const place = (file: WaitingFile): number => this.#listing.includes(file.id) ? this.#listing.indexOf(file.id) : this.#listing.length;
        return all.sort((a, b) => place(a) - place(b));
    }
    waitingUnread(): number {
        return this.#unread;
    }
    waitingFailed(): boolean {
        return this.#waitingFailed;
    }
    held(messageId: string): WaitingFile | undefined {
        return this.#waiters.get(messageId)?.shown;
    }
    async answer(messageId: string, give: boolean): Promise<CommandResult> {
        const before = this.held(messageId);
        if (before?.state === 'unsure')
            return { ok: false, message: 'Hatchling hasn’t said yet what came of your answer.' };
        if (before?.state !== 'waits')
            return { ok: false, message: 'That file no longer waits for you.' };
        if (before.answering !== null)
            return { ok: false, message: 'Your answer is on its way already.' };
        const number = ++this.#answers;
        this.#hear(messageId, { answering: give, answered: give }, { asked: number });
        this.#changed();
        const ask = (): Promise<Reply> => this.#client.request(this.#nextId(), { action: 'answer_file', upload_id: messageId, give });
        // One file is put at a time: a yes waits for the one before it to be answered.
        const asked = give ? this.#yes.then(ask) : ask();
        if (give)
            this.#yes = asked;
        // A yes may wait its turn at the agent's disk, as a file's end does.
        const reply = await within(asked, give ? this.#waits.end : this.#waits.step);
        if (reply !== 'late')
            return this.#answeredFor(messageId, give, number, reply);
        void asked.then(late => this.#answeredFor(messageId, give, number, late));
        this.#lost(messageId, number);
        this.#changed();
        void this.refresh();
        return { ok: false, message: NOT_HEARD };
    }
    /** What `reply` says of the owner's answer for that file, their answer `number`. */
    #answeredFor(messageId: string, give: boolean, number: number, reply: Reply): CommandResult {
        const result = this.#heardBack(messageId, give, number, reply);
        this.#changed();
        // Whatever was said: the list has it, or not.
        void this.refresh();
        return result;
    }
    #heardBack(messageId: string, give: boolean, number: number, reply: Reply): CommandResult {
        // Never sent, as the app wasn't connected: nothing changed.
        if (reply.kind === 'unsent') {
            this.#waitsOn(messageId, number);
            return { ok: false, message: `Not connected. ${STILL_WAITS}` };
        }
        const result = reply.kind === 'answered' ? reply.result : null;
        const reason = result?.result === 'file_in_refused' ? result.reason : null;
        // By the broker's word none waits by that id: answered elsewhere, or let go of.
        if (reason?.refusal === 'unknown_upload') {
            this.#open(messageId, number, { state: 'over', answering: null, answered: null }, 0);
            return { ok: false, message: 'That file no longer waits for you. The Library, under Given to the agent, lists what the agent has.' };
        }
        if (result?.result === 'file_answered' && result.upload_id === messageId && result.give === give) {
            this.#did(messageId, give);
            return { ok: true, message: give ? 'It’s in the agent’s inbox now.' : 'The agent wasn’t given it. Hatchling’s copy is deleted.' };
        }
        const why = result?.result === 'refused' ? `${NOT_ANSWERED[result.reason]} ${STILL_WAITS}` : reason === null ? null : notAnswered(reason);
        if (why !== null) {
            this.#waitsOn(messageId, number);
            return { ok: false, message: why };
        }
        this.#lost(messageId, number);
        return { ok: false, message: NOT_HEARD };
    }
    /** The broker did as the owner answered. */
    #did(messageId: string, give: boolean): void {
        const waited = this.held(messageId);
        const isOpen = waited?.answering === true;
        // Put in, no run is told of it yet: known before its own event, which may be lost.
        if (give && waited !== undefined)
            this.#untold.set(messageId, waited.chatId);
        // The file's own event says so too, with its name in the inbox: a moment later, unless it's lost.
        if (give && isOpen)
            this.#hear(messageId, {}, { isDone: true });
        else
            this.#hear(messageId, { state: give ? 'given' : 'let_go', answering: null, answered: give }, { asked: 0 });
    }
    /** The owner's answer `number` changed nothing, and the file waits as it did. */
    #waitsOn(messageId: string, number: number): void {
        this.#open(messageId, number, { state: 'waits', answering: null, answered: null }, 0);
    }
    /** What came of the owner's answer `number` isn't known: what's said of it later still counts. */
    #lost(messageId: string, number: number): void {
        this.#open(messageId, number, { state: 'unsure', answering: null }, number);
    }
    /** Keeps `shown` for a file whose answer `number` nothing settled yet: not over what was heard of it since. */
    #open(messageId: string, number: number, shown: Partial<WaitingFile>, asked: number): void {
        if (this.#waiters.get(messageId)?.asked === number)
            this.#hear(messageId, shown, { asked });
    }
    /** Something was heard of a file that waits, unless it's in since. */
    #hear(messageId: string, shown: Partial<WaitingFile>, heard: Partial<Waiter> = {}): void {
        const known = this.#waiters.get(messageId);
        if (known !== undefined)
            // Told again, it's no new word.
            this.#waiters.set(messageId, { ...known, after: this.#reads, opened: known.shown.state === shown.state ? known.opened : this.#opened, ...heard, shown: { ...known.shown, ...shown } });
    }
    /** The file waits, as far as is known: what became of it since, if anything did, is kept. */
    #hold(file: Pick<WaitingFile, 'id' | 'chatId' | 'name' | 'bytes' | 'since'>, isRetold = false): void {
        if (!this.#waiters.has(file.id) && !this.#given.has(file.id))
            this.#waiters.set(file.id, { shown: { ...file, state: isRetold ? 'unsure' : 'waits', answering: null, answered: null, removed: false }, isDone: false, isRetold, asked: 0, after: this.#reads, opened: this.#opened });
    }
    /** The stream's word that a file waits for the owner's yes, or no longer does and isn't in: a send not confirmed is settled by it. */
    observeHeld(event: FileHeld): void {
        const id = event.message_id;
        // One from before the app was connected may be answered for since: what follows it says, or the list.
        const isRetold = !this.#client.hasKept();
        this.#hold({ id, chatId: appChat(event.chat_id), name: event.name, bytes: event.bytes, since: event.since }, isRetold);
        if (event.state !== 'waits')
            this.#hear(id, { state: event.state, answering: null }, { asked: 0, isDone: false, isRetold: false });
        // Said just now of one it wasn't known of: that's what holds, whether a list can be read or not.
        else if (!isRetold && ['unsure', 'unconfirmed', 'over'].includes(this.held(id)?.state ?? ''))
            this.#hear(id, { state: 'waits', answered: null }, { asked: 0, isRetold: false });
        this.#settle(id);
        void this.refresh();
    }
    /**
     * Keeps what the last list of those that wait says of each file, where it
     * was asked for after what was last heard of it. One it has waits, but for
     * one the broker said on the same connection it gave or let go of. One it
     * hasn't no longer does, once what was missed is in: before, the file's own
     * word may still come. Whether anything is another for it.
     */
    #conclude(): boolean {
        const before = [...this.#waiters.values()];
        for (const [id, { shown, isDone, isRetold, after, opened }] of this.#waiters) {
            const isListed = this.#waitingListed > after;
            // An answer on its way: what the list says was so before it.
            const isOpen = shown.answering !== null && !isDone;
            const isPast = shown.state !== 'waits' && shown.state !== 'unsure';
            const isSaid = isDone || shown.state === 'given' || shown.state === 'let_go';
            if (isListed && !isOpen && this.#listing.includes(id) && (!isSaid || this.#waitingOpened > opened)) {
                this.#set(id, 'waits', null);
                this.#untold.delete(id);
            }
            else if (isListed && !isOpen && !isPast && this.caughtUp())
                this.#set(id, isDone ? 'given' : shown.answered === true ? 'unconfirmed' : 'over', shown.answered);
            else if (isDone && !this.#ready)
                this.#set(id, 'given', true);
            // With no list, its own word is the last there is.
            else if (isRetold && this.#waitingFailed && this.#ready && this.#client.hasKept())
                this.#set(id, 'waits', null);
        }
        return before.some(kept => this.#waiters.get(kept.shown.id) !== kept);
    }
    /** Keeps `state` for a file, unless that's what is kept: nothing is asked about it any more. */
    #set(id: string, state: WaitingFile['state'], answered: boolean | null): void {
        const known = this.#waiters.get(id);
        if (known !== undefined && (known.shown.state !== state || known.isDone || known.isRetold))
            this.#waiters.set(id, { ...known, shown: { ...known.shown, state, answering: null, answered, removed: state !== 'waits' && known.shown.removed }, isDone: false, isRetold: false, asked: 0 });
    }
    /** The send of the file `messageId` is over: that message says what came of it. */
    #settle(messageId: string): void {
        for (const send of this.#sends)
            if (send.uploadId === messageId)
                this.#placed.set(send.id, messageId);
        this.#sends = this.#sends.filter(send => send.uploadId !== messageId);
    }
    current(): InboxState {
        return this.#state;
    }
    fresh(): boolean {
        return this.#fresh;
    }
    /**
     * Whether what was missed while the connection was down is in: the
     * broker's welcome says how far that goes. Waited for only so long.
     */
    caughtUp(): boolean {
        return this.#ready && this.#client.hasKept() || this.#hasWaited;
    }
    missed(): string | null {
        return this.#hasWaited ? `missed-${this.#opened}` : null;
    }
    untold(chatId: string): readonly string[] {
        return [...this.#untold].flatMap(([id, chat]) => chat === chatId ? [id] : []);
    }
    /** The owner said something in the chat the broker calls `wire`: a run starts with it, told of the files put before, but for one that joins a run, as the agent was working. */
    told(wire: string, isWorking: boolean): void {
        if (!isWorking)
            for (const id of this.untold(appChat(wire)))
                if (!this.#isKeptBack(id))
                    this.#untold.delete(id);
    }
    /**
     * Whether the broker tells no run of the file yet: it holds a secret, and
     * the owner hasn't allowed it. What was said while the app wasn't here
     * doesn't say whether they had, elsewhere or before: that isn't asked again.
     */
    #isKeptBack(messageId: string): boolean {
        const file = this.given(messageId);
        return this.#client.hasKept() && file?.holdsSecret === true && !file.removed && !this.#allowed.has(messageId);
    }
    async tell(messageId: string, settled: (word: FileWord) => void): Promise<FileWord> {
        // The message's id is the one the broker gave the file as it was begun: no other file's, whatever its name.
        const asked = this.#client.request(this.#nextId(), { action: 'answer_file', upload_id: messageId, give: true });
        const reply = await within(asked, this.#waits.step);
        if (reply !== 'late')
            return this.#word(messageId, reply);
        void asked.then(late => settled(this.#word(messageId, late)));
        return 'late';
    }
    /** What `reply` says of the owner's word on that file. */
    #word(messageId: string, reply: Reply): FileWord {
        if (reply.kind !== 'answered')
            return 'lost';
        const { result } = reply;
        const isTold = result.result === 'file_answered' && result.upload_id === messageId && result.give;
        if (!isTold && !(result.result === 'file_in_refused' && result.reason.refusal === 'unknown_upload'))
            return 'failed';
        this.#allowed.add(messageId);
        return isTold ? 'told' : 'gone';
    }
    guard(ask: (chatId: string, isSound: boolean) => string): void {
        // A call is in the main chat.
        this.#client.guard((wire, isSound) => ask(wire === null ? MAIN_CHAT : appChat(wire), isSound));
    }
    /**
     * The stream's word that a file was put: the chat shows it, and a send
     * not confirmed is settled by it. The client tells the app once the event
     * is applied; nothing is drawn from here.
     */
    observe(event: FileIn): void {
        // One told again, as after a restart, is no new one.
        if (!this.#heard.has(event.message_id))
            this.#untold.set(event.message_id, appChat(event.chat_id));
        this.#heard.add(event.message_id);
        // One that waited is in by the owner's yes, here or elsewhere: they aren't asked again.
        if (this.#waiters.delete(event.message_id))
            this.#allowed.add(event.message_id);
        this.#keep(event.message_id, { name: event.name, placedAs: event.placed_as, bytes: event.bytes, holdsSecret: event.holds_secret, removed: false });
        this.#settle(event.message_id);
        void this.refresh();
    }
    #keep(messageId: string, file: GivenFile): void {
        const known = this.#given.get(messageId);
        this.#given.set(messageId, { ...file, removed: known?.removed ?? file.removed, after: known?.after ?? this.#reads, opened: known?.opened ?? this.#opened });
    }
    /** Reads both lists again: what's waited for is the inbox's. */
    refresh(): Promise<void> {
        const inbox = this.#inboxList.again();
        void this.#waitingList.again();
        return inbox;
    }
    opened(): Promise<void> {
        return this.#ready ? this.refresh() : Promise.resolve();
    }
    async #readInbox(read: number): Promise<void> {
        const reply = await this.#client.request(this.#nextId(), { action: 'list_inbox' });
        if (reply.kind !== 'answered')
            this.#state = { kind: 'failed', detail: reply.detail };
        else if (reply.result.result === 'inbox') {
            const files = reply.result.files.filter(file => isInboxName(file.name)).map(file => ({ name: file.name, bytes: file.bytes }));
            this.#state = { kind: 'read', files };
            this.#fresh = true;
            // Kept, as a list that can't be read later says nothing of them.
            for (const [id, file] of this.#given)
                if (read > file.after)
                    this.#given.set(id, { ...file, removed: file.removed || !files.some(each => each.name === file.placedAs) });
            // The broker's answer didn't say the name one has there: any of its size that's no other's may be it.
            const names = new Set([...this.#given.values()].map(file => file.placedAs));
            for (const [id, kept] of this.#waiters)
                if (read > kept.after && (kept.isDone || kept.shown.state === 'given') && !files.some(each => each.bytes === kept.shown.bytes && !names.has(each.name)))
                    this.#waiters.set(id, { ...kept, shown: { ...kept.shown, removed: true } });
        }
        else if (reply.result.result === 'file_in_refused' && reply.result.reason.refusal === 'no_room')
            this.#state = { kind: 'failed', detail: 'The agent’s computer isn’t on, so its inbox can’t be read.' };
        else
            this.#state = { kind: 'failed', detail: reply.result.result === 'refused' ? NOT_READ[reply.result.reason] : UNEXPECTED };
        this.#changed();
    }
    /** The files that wait for the owner's yes, which aren't in the inbox: one list may be read where the other can't. */
    async #readWaiting(read: number): Promise<void> {
        const reply = await this.#client.request(this.#nextId(), { action: 'list_waiting' });
        const listed = reply.kind === 'answered' && reply.result.result === 'waiting_files' ? reply.result : null;
        this.#waitingFailed = listed === null;
        if (listed !== null) {
            this.#listing = listed.files.map(file => file.upload_id);
            this.#waitingListed = read;
            this.#waitingOpened = this.#opened;
            this.#unread = listed.unread ?? 0;
            for (const { upload_id: id, name, bytes, since } of listed.files) {
                // One known to be in that waits all the same, as after a backup was put back, isn't in: said on this connection, it's listed while it's being given.
                if (this.#opened > (this.#given.get(id)?.opened ?? this.#opened)) {
                    this.#given.delete(id);
                    this.#allowed.delete(id);
                    this.#untold.delete(id);
                    this.#heard.delete(id);
                }
                // The list doesn't say the chat: files are given in the main one alone.
                this.#hold({ id, chatId: MAIN_CHAT, name, bytes, since });
                this.#settle(id);
            }
        }
        this.#conclude();
        this.#changed();
    }
    /** Takes a file out; the list is read again before this answers. */
    async remove(placedAs: string): Promise<CommandResult> {
        if (!isInboxName(placedAs))
            return { ok: false, message: 'That isn’t a file in the agent’s inbox.' };
        const reply = await this.#client.request(this.#nextId(), { action: 'remove_inbox_file', name: placedAs });
        if (reply.kind !== 'answered')
            return { ok: false, message: reply.detail };
        const result = reply.result;
        if (result.result === 'inbox_file_removed')
            for (const [id, file] of this.#given)
                if (file.placedAs === placedAs)
                    this.#given.set(id, { ...file, removed: true });
        await this.refresh();
        if (result.result === 'inbox_file_removed')
            return { ok: true, message: 'Removed from the agent’s inbox.' };
        if (result.result === 'file_in_refused' && result.reason.refusal === 'refused')
            return { ok: false, message: `The agent’s inbox didn’t remove it: ${sentence(result.reason.said)}.` };
        if (result.result === 'file_in_refused' && result.reason.refusal === 'no_room')
            return { ok: false, message: 'The agent’s computer isn’t on, so nothing can be removed from its inbox.' };
        return { ok: false, message: result.result === 'refused' ? NOT_REMOVED[result.reason] : UNEXPECTED };
    }
    /** Sends the next file waiting, when none is being sent. A send that throws ends as not put, and the next goes on. */
    #pump(): void {
        if (this.#current !== null)
            return;
        const next = this.#sends.find(send => send.state === 'waiting');
        if (next === undefined)
            return;
        const current = this.#current = { id: next.id };
        const isLetGo = (): boolean => this.#current !== current;
        void this.#send(next, isLetGo).catch((): Held => ({ id: next.id, chatId: next.chatId, name: next.name, bytes: next.bytes, file: next.file, state: 'refused', detail: `${UNEXPECTED} ${NOTHING_PUT}`, retry: true })).then(ended => {
            if (isLetGo())
                return;
            // A file put is let go here: the chat shows it.
            if (ended === null)
                this.#sends = this.#sends.filter(held => held.id !== next.id);
            else
                this.#replace(ended);
            this.#current = null;
            this.#changed();
            this.#pump();
        });
    }
    #replace(send: Held): void {
        this.#sends = this.#sends.map(held => held.id === send.id ? send : held);
    }
    /** Sends `send` from its beginning to its end: how it ended, or none when it was put. Once it's let go of, nothing more of it goes. */
    async #send(send: Held, isLetGo: () => boolean): Promise<Held | null> {
        const base = { id: send.id, chatId: send.chatId, name: send.name, bytes: send.bytes, file: send.file };
        const refused = (detail: string, retry: boolean): Held => ({ ...base, state: 'refused', detail, retry });
        const begun = await this.#step({ action: 'begin_file_in', chat_id: wireChat(send.chatId), name: send.name, bytes: send.bytes }, this.#waits.step);
        if (isLetGo())
            return null;
        if (!begun.ok)
            return refused(UNANSWERED[begun.why], true);
        if (begun.result.result !== 'file_in_begun' || begun.result.part_bytes < 1)
            return this.#answered(begun.result, refused);
        const uploadId = begun.result.upload_id;
        // Never more than a part this app sends, whatever the broker says.
        const size = Math.min(begun.result.part_bytes, PART_BYTES);
        const parts = Math.ceil(send.bytes / size);
        // The app is drawn again at most about twenty times a file, not once a part.
        const every = Math.max(1, Math.ceil(parts / 20));
        for (let seq = 0; seq < parts; seq++) {
            this.#replace({ ...base, state: 'sending', sent: seq, parts, uploadId });
            if (seq % every === 0)
                this.#changed();
            let read: ArrayBuffer | 'late';
            try {
                // A file kept elsewhere may never come, and nor may an error.
                read = await within(send.file.slice(seq * size, (seq + 1) * size).arrayBuffer(), this.#waits.step);
            }
            catch {
                return refused(`The file couldn’t be read: it may have changed or moved. ${NOTHING_PUT}`, true);
            }
            if (isLetGo())
                return null;
            if (read === 'late')
                return refused(`The file couldn’t be read in time. ${NOTHING_PUT}`, true);
            const taken = await this.#step({ action: 'file_in_part', upload_id: uploadId, seq, data: base64(new Uint8Array(read)) }, this.#waits.step);
            if (isLetGo())
                return null;
            if (!taken.ok)
                return refused(UNANSWERED[taken.why], true);
            const result = taken.result;
            if (result.result !== 'file_in_part_taken' || result.upload_id !== uploadId || result.seq !== seq)
                return this.#answered(result, refused);
        }
        this.#replace({ ...base, state: 'sending', sent: parts, parts, uploadId });
        this.#changed();
        const unknown: Held = { ...base, state: 'unknown', detail: NOT_CONFIRMED, uploadId };
        // Once the end is sent the file may be put: any answer short of the
        // broker's word that it was, or wasn't, is not knowing. Without a
        // connection it isn't got to: the file was let go of as that was lost.
        const ended = await this.#step({ action: 'end_file_in', upload_id: uploadId }, this.#waits.end);
        if (!ended.ok)
            return unknown;
        const result = ended.result;
        if (result.result === 'file_in_placed' && result.upload_id === uploadId) {
            const file = result.file;
            this.#keep(file.message_id, { name: file.name, placedAs: file.placed_as, bytes: file.bytes, holdsSecret: file.holds_secret, removed: false });
            this.#placed.set(send.id, file.message_id);
            void this.refresh();
            return null;
        }
        // It waits for the owner's yes, where the agent can't reach it: not put, and not refused.
        if (result.result === 'file_in_waits' && result.file.upload_id === uploadId) {
            const file = result.file;
            this.#hold({ id: uploadId, chatId: send.chatId, name: file.name, bytes: file.bytes, since: file.since });
            this.#placed.set(send.id, uploadId);
            void this.refresh();
            return null;
        }
        // Refused before the broker took it, or by the inbox in its words: not put.
        if (result.result === 'refused' || (result.result === 'file_in_refused' && result.reason.refusal !== 'unknown')) {
            // On a full disk one that was refused may wait all the same: the list says.
            void this.refresh();
            return { ...this.#answered(result, refused), uploadId };
        }
        return unknown;
    }
    /** Asks `action` within `ms`: its answer, or why there was none. */
    async #step(action: UiAction, ms: number): Promise<Step> {
        const reply = await within(this.#client.request(this.#nextId(), action), ms);
        if (reply === 'late')
            return { ok: false, why: 'late' };
        if (reply.kind !== 'answered')
            return { ok: false, why: reply.kind === 'unsent' ? 'unsent' : 'lost' };
        return { ok: true, result: reply.result };
    }
    /** How a send ended on an answer that wasn't the next step's. */
    #answered(result: Answer, refused: (detail: string, retry: boolean) => Held): Held {
        if (result.result === 'file_in_refused')
            return refused(...refusal(result.reason));
        if (result.result === 'refused')
            return refused(...REFUSED[result.reason]);
        return refused(`${UNEXPECTED} ${NOTHING_PUT}`, false);
    }
    /** Read the inbox each time the connection opens. */
    #watch(): void {
        const ready = this.#client.connection().kind === 'ready';
        if (ready && !this.#ready) {
            // What the last connection couldn't, this one may.
            if (this.#state.kind === 'failed')
                this.#state = { kind: 'unread' };
            this.#waitingFailed = false;
            this.#opened++;
            this.#stopWaiting = this.#client.after(() => {
                this.#hasWaited = true;
                this.#conclude();
                this.#changed();
            }, this.#waits.list);
            void this.refresh();
        }
        if (!ready) {
            this.#fresh = this.#hasWaited = false;
            this.#stopWaiting();
        }
        else if (this.#client.hasKept()) {
            this.#hasWaited = false;
            this.#stopWaiting();
        }
        const isLost = this.#ready && !ready;
        this.#ready = ready;
        // What was missed may be in now, or the connection lost.
        if (this.#conclude())
            this.#changed();
        // One waiting on its own file wouldn't hear of it, and nor would the owner.
        const current = this.#sends.find(send => send.id === this.#current?.id && isStoppable(send));
        if (isLost && current !== undefined) {
            this.#current = null;
            this.#replace({ id: current.id, chatId: current.chatId, name: current.name, bytes: current.bytes, file: current.file, state: 'refused', detail: UNANSWERED.lost, retry: true });
            this.#changed();
            this.#pump();
        }
    }
}
