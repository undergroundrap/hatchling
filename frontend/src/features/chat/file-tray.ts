// The files the owner has put beside a message, and their going with it
// (WO-041, #612). Nothing leaves the page before the owner sends. Then the
// files go first, one at a time, and the message once every one is in the
// agent's inbox: the broker tells a run of the files that were in when it
// started, so this order has the agent told of them with the message. The
// message stays in its box until it goes, and anything that stops the files
// stops it: what went wrong is said, and the owner sends again.
//
// A file that's in stays in, whatever became of the message it was to go
// with, and the agent is told of it with the next one. So the files no message
// has followed yet are kept apart from the message on its way: one that holds
// a secret has each of the chat's messages wait for the owner's word, till
// they give it or the file is out of the inbox.
import type { FileSend, GivenFile, InboxPort } from '../../session/inbox.js';
/** A file chosen, not sent yet. */
export interface StagedFile {
    readonly id: string;
    readonly chatId: string;
    readonly name: string;
    readonly bytes: number;
    readonly file: File;
}
/**
 * Where files on their way with a message are: waiting for the connection;
 * going; in, with a file the owner has to look at first, as it holds a
 * secret; or in, while the agent finishes what it's doing. A message sent
 * meanwhile would join that, which isn't told of the files.
 */
export type TrayStage = 'connection' | 'files' | 'secret' | 'answer';
/**
 * Why a message with files didn't go: a file didn't arrive; the connection
 * was lost once one had; the message was changed; the file with a secret was
 * taken out; a new conversation was asked for; or it can't be sent now.
 */
export type TrayStop = 'failed' | 'lost' | 'changed' | 'removed' | 'conversation' | 'blocked';
/** What the tray needs of the app. */
export interface TrayNeeds {
    readonly inbox: InboxPort;
    /** The chats a file may be given in. */
    chats(): readonly string[];
    connected(): boolean;
    /** Whether the agent is at work on something a message sent now would join. */
    working(chatId: string): boolean;
    /** What's in the chat's message box. */
    draft(chatId: string): string;
    /** The chat's messages that say a file is in, with none of the owner's after them: the agent isn't told of those files yet. */
    untold(chatId: string): readonly string[];
    /** How many of the messages sent from here the broker has taken. */
    taken(chatId: string): number;
    /** Whether a message already sent from the box waits in the outbox. */
    queued(chatId: string): boolean;
    /** Where the chat's open conversation starts: another answer, another conversation. */
    conversation(chatId: string): string;
    /** Sends the message, and empties its box: whether it could. */
    deliver(chatId: string, text: string): boolean;
    /** What waits in the outbox may go on. */
    resume(): void;
    /** Something of the tray's changed. */
    changed(): void;
    /** A message waits for the owner's word on a file with a secret. */
    asks(chatId: string): void;
    /** What was sent didn't go, whatever page the owner is on; `hasWords`, a message with it. */
    stopped(why: TrayStop, hasWords: boolean): void;
}
/** A message, and the files it waits for. */
interface Batch {
    readonly chatId: string;
    readonly text: string;
    /** Where the conversation it was written in starts. */
    readonly conversation: string;
    /** It's in the outbox, not in its box: a file with a secret came in before it went. */
    readonly isQueued: boolean;
    ids: readonly string[];
    stage: TrayStage;
    /** The files the owner was asked about. */
    asked: readonly string[];
    /** The owner has it go without waiting for the agent. */
    isNow: boolean;
}
/** A file that's in, with no message after it yet. */
interface Kept {
    /** The owner has a message go though it holds a secret. */
    isAllowed: boolean;
    /** The connection was lost since it came in: how many messages the broker had taken by then. */
    lostAt: number | null;
    /** The owner was told that. */
    isLostSaid: boolean;
}
const isGoing = (send: FileSend): boolean => send.state === 'waiting' || send.state === 'sending';
/** Whether sending `send` again could work. */
const isAgain = (send: FileSend): boolean => send.state === 'refused' && send.retry;
export class FileTray {
    readonly #needs: TrayNeeds;
    #staged: readonly StagedFile[] = [];
    #batch: Batch | null = null;
    /** The files in with no message after them, by their chat and the message that says so. */
    readonly #kept = new Map<string, Map<string, Kept>>();
    readonly #stops = new Map<string, TrayStop>();
    #serial = 0;
    constructor(needs: TrayNeeds) {
        this.#needs = needs;
    }
    /** Puts `files` beside the chat's message: false where none is taken, or while its message is going. One too large is refused at once, and isn't beside it. */
    add(chatId: string, files: readonly File[]): boolean {
        const inbox = this.#needs.inbox;
        if (!inbox.takes(chatId) || this.holdsBox(chatId))
            return false;
        for (const file of files) {
            if (file.size > inbox.limit)
                inbox.give(chatId, file);
            else
                this.#staged = [...this.#staged, { id: `staged-${++this.#serial}`, chatId, name: file.name, bytes: file.size, file }];
        }
        this.#needs.changed();
        return true;
    }
    /** Takes away a file that hasn't been sent, or lets go of one that ended without being put. */
    remove(id: string): void {
        this.#staged = this.#staged.filter(file => file.id !== id);
        this.#needs.inbox.dismiss(id);
        this.#needs.changed();
    }
    /** The files beside the chat's message, not sent yet. */
    staged(chatId: string): readonly StagedFile[] {
        return this.#staged.filter(file => file.chatId === chatId);
    }
    /** The files being sent in the chat, or that ended without being put. */
    sends(chatId: string): readonly FileSend[] {
        return this.#needs.inbox.sends(chatId);
    }
    /** Whether Send has files to send: chosen, or to try again. */
    hasFiles(chatId: string): boolean {
        return this.staged(chatId).length > 0 || this.sends(chatId).some(isAgain);
    }
    /** Whether leaving the page would lose a file, or a message on its way with one. One in the outbox is the outbox's. */
    get holds(): boolean {
        return this.#staged.length > 0 || this.#batch?.isQueued === false || this.#needs.chats().some(chatId => this.sends(chatId).some(send => isGoing(send) || isAgain(send)));
    }
    /** The chat whose message is on its way with files, or waits for the owner's word, if one is. */
    get chatId(): string | null {
        return this.#batch?.chatId ?? null;
    }
    /** Where the chat's message and its files are, while they go. */
    stage(chatId: string): TrayStage | null {
        return this.#batch?.chatId === chatId ? this.#batch.stage : null;
    }
    /** Whether the chat's message is on its way, and still in its box: nothing is written there meanwhile. */
    holdsBox(chatId: string): boolean {
        return this.#batch?.chatId === chatId && !this.#batch.isQueued;
    }
    /** How many files are beside the chat's message, or on their way with it, or in already. */
    count(chatId: string): number {
        if (this.stage(chatId) === 'answer')
            return Math.max(1, this.#kept.get(chatId)?.size ?? 0);
        const going = this.#batch?.chatId === chatId ? this.#batch.ids.length : 0;
        return Math.max(1, going + this.staged(chatId).length);
    }
    /** Whether files are going with words. */
    withWords(chatId: string): boolean {
        return this.#batch?.chatId === chatId && this.#batch.text !== '';
    }
    /** Why the chat's message didn't go, while that still matters. */
    stop(chatId: string): TrayStop | null {
        const stop = this.#stops.get(chatId) ?? null;
        return stop === 'failed' && !this.sends(chatId).some(send => !isGoing(send)) ? null : stop;
    }
    /** The files the chat's message waits for the owner's word on: none unless it does. */
    secrets(chatId: string): readonly GivenFile[] {
        return this.stage(chatId) === 'secret' ? this.#held(chatId).map(([, file]) => file) : [];
    }
    /** Whether nothing may be sent in the chat before the owner has said so: a file that's in holds a secret. */
    waits(chatId: string): boolean {
        this.#look();
        return this.#held(chatId).length > 0;
    }
    /** Sends the chat's files, then `text`: false when nothing is waited for, and the message is to go by itself. */
    send(chatId: string, text: string): boolean {
        if (this.holdsBox(chatId))
            return true;
        this.#stops.delete(chatId);
        const hasFiles = this.hasFiles(chatId) || this.sends(chatId).some(isGoing);
        // It goes after the one in the outbox, which waits for the owner's word, and so then does this.
        if (!hasFiles && (text === '' || this.stage(chatId) !== null || !this.#isWaitedFor(chatId)))
            return false;
        // One message with files at a time, for the whole app.
        if (this.#batch !== null) {
            this.#stopped(chatId, 'blocked', text !== '');
            return true;
        }
        this.#batch = { chatId, text, conversation: this.#needs.conversation(chatId), isQueued: false, ids: [], stage: 'connection', asked: [], isNow: false };
        this.step();
        this.#needs.changed();
        return true;
    }
    /** The message goes now, into what the agent is doing. */
    now(): void {
        if (this.#batch !== null)
            this.#batch.isNow = true;
        this.step();
    }
    /** The message goes though a file holds a secret: each one it was asked about, whatever becomes of this message. */
    anyway(): void {
        const batch = this.#batch;
        if (batch?.stage !== 'secret')
            return;
        for (const [kept] of this.#held(batch.chatId))
            kept.isAllowed = true;
        batch.stage = 'files';
        this.step();
        this.#needs.changed();
    }
    /** The owner holds the message back: files that haven't begun are beside it again. One in the outbox is held back there. */
    hold(): void {
        if (this.#batch?.isQueued !== false)
            return;
        this.#takeBack();
        this.#needs.changed();
    }
    /** A new conversation was asked for in the chat: a message still in its box doesn't go into it. */
    moved(chatId: string): void {
        if (this.holdsBox(chatId))
            this.#end('conversation');
    }
    /** Goes on, if it can: asked each time the app hears anything. */
    step(): void {
        this.#look();
        const batch = this.#batch;
        if (batch === null)
            this.#watchOutbox();
        else if (batch.isQueued)
            this.#stepQueued(batch);
        else
            this.#step(batch);
    }
    #step(batch: Batch): void {
        const { chatId, text } = batch;
        if (this.#needs.conversation(chatId) !== batch.conversation) {
            this.#end('conversation');
            return;
        }
        if (this.#needs.draft(chatId) !== text) {
            this.#end('changed');
            return;
        }
        if (batch.stage === 'connection') {
            if (!this.#needs.connected())
                return;
            batch.stage = 'files';
            this.#give(batch);
            this.#look();
        }
        const sends = this.sends(chatId).filter(send => batch.ids.includes(send.id));
        if (sends.some(isGoing))
            return;
        const lost = [...this.#kept.get(chatId)?.values() ?? []].filter(kept => kept.lostAt !== null && !kept.isLostSaid);
        if (lost.length > 0 && text !== '') {
            for (const kept of lost)
                kept.isLostSaid = true;
            this.#end('lost');
        }
        else if (sends.length > 0)
            this.#end('failed');
        else if (text === '')
            this.#done();
        else if (this.#held(chatId).length > 0)
            this.#ask(batch);
        else if (batch.stage === 'secret' && this.#isOut(batch))
            this.#end('removed');
        else if (!batch.isNow && (this.#kept.get(chatId)?.size ?? 0) > 0 && this.#needs.working(chatId))
            this.#at(batch, 'answer');
        else {
            this.#done();
            if (!this.#needs.deliver(chatId, text))
                this.#stopped(chatId, 'blocked', true);
        }
    }
    /** A message in the outbox waits for the owner's word as one in its box does. */
    #watchOutbox(): void {
        const chatId = this.#needs.connected() ? this.#needs.chats().find(each => this.#held(each).length > 0 && this.#needs.queued(each)) : undefined;
        if (chatId === undefined)
            return;
        this.#batch = { chatId, text: '', conversation: '', isQueued: true, ids: [], stage: 'files', asked: [], isNow: false };
        this.#ask(this.#batch);
    }
    #stepQueued(batch: Batch): void {
        if (this.#held(batch.chatId).length > 0 && this.#needs.queued(batch.chatId))
            this.#ask(batch);
        else {
            this.#done();
            this.#needs.resume();
        }
    }
    /** Looks again at which files are in with no message after them. */
    #look(): void {
        const { inbox } = this.#needs;
        const isConnected = this.#needs.connected();
        for (const chatId of this.#needs.chats()) {
            const all = this.#kept.get(chatId) ?? new Map<string, Kept>();
            this.#kept.set(chatId, all);
            const going = this.#batch?.chatId === chatId ? this.#batch.ids.flatMap(id => inbox.placed(id) ?? []) : [];
            const untold = new Set([...this.#needs.untold(chatId), ...going]);
            for (const id of untold)
                if (!all.has(id))
                    all.set(id, { isAllowed: false, lostAt: null, isLostSaid: false });
            const taken = this.#needs.taken(chatId);
            for (const [id, kept] of all) {
                // After a loss the chat is told again from its start, so what follows the file there says nothing: only a message sent since does.
                const isTold = kept.lostAt === null ? !untold.has(id) : taken > kept.lostAt;
                if (isTold || inbox.given(id)?.removed !== false)
                    all.delete(id);
                else if (!isConnected)
                    kept.lostAt ??= taken;
            }
        }
    }
    /** The files in the chat's inbox that hold a secret, with no message after them, and not allowed by the owner. */
    #held(chatId: string): readonly (readonly [
        Kept,
        GivenFile,
        string
    ])[] {
        return [...this.#kept.get(chatId) ?? []].flatMap(([id, kept]) => {
            const file = this.#needs.inbox.given(id);
            return file !== undefined && file.holdsSecret && !file.removed && !kept.isAllowed ? [[kept, file, id] as const] : [];
        });
    }
    /** Whether a message alone has something to wait for: the owner's word, their being told of a loss, or a run that isn't told of what's in. */
    #isWaitedFor(chatId: string): boolean {
        if (this.waits(chatId))
            return true;
        const kept = [...this.#kept.get(chatId)?.values() ?? []];
        return kept.some(one => one.lostAt !== null && !one.isLostSaid) || (kept.length > 0 && this.#needs.working(chatId));
    }
    /** Whether a file the owner was asked about was taken out. */
    #isOut(batch: Batch): boolean {
        return batch.asked.some(id => this.#needs.inbox.given(id)?.removed === true);
    }
    /** Has every file of `batch` go: those to try again, those already on their way, then those chosen. */
    #give(batch: Batch): void {
        const inbox = this.#needs.inbox;
        const before = this.sends(batch.chatId).filter(send => isGoing(send) || isAgain(send));
        const staged = this.staged(batch.chatId);
        this.#staged = this.#staged.filter(file => file.chatId !== batch.chatId);
        // Each one asked for tells the app, which steps: not before all of them are known.
        this.#batch = null;
        for (const send of before.filter(isAgain))
            inbox.retry(send.id);
        batch.ids = [...before.map(send => send.id), ...staged.map(file => inbox.give(batch.chatId, file.file))];
        this.#batch = batch;
    }
    /** Waits for the owner's word on every file held. */
    #ask(batch: Batch): void {
        batch.asked = [...new Set([...batch.asked, ...this.#held(batch.chatId).map(([, , id]) => id)])];
        const isNew = batch.stage !== 'secret';
        this.#at(batch, 'secret');
        if (isNew)
            this.#needs.asks(batch.chatId);
    }
    #at(batch: Batch, stage: TrayStage): void {
        if (batch.stage === stage)
            return;
        batch.stage = stage;
        this.#needs.changed();
    }
    #done(): void {
        this.#batch = null;
        this.#needs.changed();
    }
    /** The files of the message on its way that haven't begun are beside it again. */
    #takeBack(): void {
        const batch = this.#batch;
        this.#batch = null;
        for (const id of batch?.ids ?? []) {
            const file = this.#needs.inbox.takeBack(id);
            if (batch !== null && file !== undefined)
                this.#staged = [...this.#staged, { id: `staged-${++this.#serial}`, chatId: batch.chatId, name: file.name, bytes: file.size, file }];
        }
    }
    #end(why: TrayStop): void {
        const batch = this.#batch;
        this.#takeBack();
        if (batch !== null)
            this.#stopped(batch.chatId, why, batch.text !== '');
    }
    #stopped(chatId: string, why: TrayStop, hasWords: boolean): void {
        this.#stops.set(chatId, why);
        this.#needs.changed();
        this.#needs.stopped(why, hasWords);
    }
}
