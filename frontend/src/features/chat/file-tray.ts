// The files the owner has put beside a message, and their going with it
// (WO-041, #612). Nothing leaves the page before the owner sends. Then the
// files go first, one at a time, and the message once every one is in the
// agent's inbox: the broker tells a run of the files that were in when it
// started, so this order has the agent told of them with the message. The
// message stays in its box until it goes, and anything that stops the files
// stops it: what went wrong is said, and the owner sends again.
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
 * taken out; or it can't be sent now.
 */
export type TrayStop = 'failed' | 'lost' | 'changed' | 'removed' | 'blocked';
/** What the tray needs of the app. */
export interface TrayNeeds {
    readonly inbox: InboxPort;
    connected(): boolean;
    /** Whether the agent is at work on something a message sent now would join. */
    working(chatId: string): boolean;
    /** What's in the chat's message box. */
    draft(chatId: string): string;
    /** Sends the message, and empties its box: whether it could. */
    deliver(chatId: string, text: string): boolean;
    /** Something of the tray's changed. */
    changed(): void;
    /** What was sent didn't go, whatever page the owner is on; `hasWords`, a message with it. */
    stopped(why: TrayStop, hasWords: boolean): void;
}
/** A message, and the files it waits for. */
interface Batch {
    readonly chatId: string;
    readonly text: string;
    ids: readonly string[];
    stage: TrayStage;
    /** The owner has it go without waiting for the agent. */
    isNow: boolean;
    /** The owner has it go though a file holds a secret. */
    isAnyway: boolean;
    /** The connection was lost with one of its files in. */
    isLost: boolean;
}
const isGoing = (send: FileSend): boolean => send.state === 'waiting' || send.state === 'sending';
/** Whether sending `send` again could work. */
const isAgain = (send: FileSend): boolean => send.state === 'refused' && send.retry;
export class FileTray {
    readonly #needs: TrayNeeds;
    #staged: readonly StagedFile[] = [];
    #batch: Batch | null = null;
    readonly #stops = new Map<string, TrayStop>();
    #serial = 0;
    constructor(needs: TrayNeeds) {
        this.#needs = needs;
    }
    /** Puts `files` beside the chat's message: false where none is taken, or while its message is going. One too large is refused at once, and isn't beside it. */
    add(chatId: string, files: readonly File[]): boolean {
        const inbox = this.#needs.inbox;
        if (!inbox.takes(chatId) || this.stage(chatId) !== null)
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
    /** Whether leaving the page would lose a file. */
    get holds(): boolean {
        return this.#staged.length > 0 || this.#batch !== null;
    }
    /** Where the chat's message and its files are, while they go. */
    stage(chatId: string): TrayStage | null {
        return this.#batch?.chatId === chatId ? this.#batch.stage : null;
    }
    /** How many files are beside the chat's message, or on their way with it. */
    count(chatId: string): number {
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
    /** The files of the message on its way that hold a secret, and are still in the inbox. */
    secrets(chatId: string): readonly GivenFile[] {
        return this.#batch?.chatId === chatId ? this.#held(this.#batch) : [];
    }
    /** Sends the chat's files, then `text`: false when it has none, and the message is to go by itself. */
    send(chatId: string, text: string): boolean {
        if (this.stage(chatId) !== null)
            return true;
        this.#stops.delete(chatId);
        if (!this.hasFiles(chatId) && !this.sends(chatId).some(isGoing))
            return false;
        // One message with files at a time, for the whole app.
        if (this.#batch !== null) {
            this.#stopped(chatId, 'blocked', text !== '');
            return true;
        }
        this.#batch = { chatId, text, ids: [], stage: 'connection', isNow: false, isAnyway: false, isLost: false };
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
    /** The message goes though a file of its holds a secret. */
    anyway(): void {
        if (this.#batch !== null)
            this.#batch.isAnyway = true;
        this.step();
    }
    /** The owner holds the message back: files that haven't begun are beside it again. */
    hold(): void {
        this.#takeBack();
        this.#needs.changed();
    }
    /** Goes on, if it can: asked each time the app hears anything. */
    step(): void {
        const batch = this.#batch;
        if (batch === null)
            return;
        const { chatId, text } = batch;
        if (this.#needs.draft(chatId) !== text) {
            this.#end('changed');
            return;
        }
        const isConnected = this.#needs.connected();
        if (batch.stage === 'connection') {
            if (!isConnected)
                return;
            batch.stage = 'files';
            this.#give(batch);
        }
        const inbox = this.#needs.inbox;
        if (!isConnected && batch.ids.some(id => inbox.placed(id) !== undefined))
            batch.isLost = true;
        const sends = this.sends(chatId).filter(send => batch.ids.includes(send.id));
        if (sends.some(isGoing))
            return;
        if (batch.isLost && text !== '')
            this.#end('lost');
        else if (sends.length > 0)
            this.#end('failed');
        else if (text === '')
            this.#done();
        else if (!batch.isAnyway && this.#held(batch).length > 0)
            this.#at(batch, 'secret');
        else if (batch.stage === 'secret' && !batch.isAnyway)
            this.#end('removed');
        else if (!batch.isNow && this.#needs.working(chatId))
            this.#at(batch, 'answer');
        else {
            this.#done();
            if (!this.#needs.deliver(chatId, text))
                this.#stopped(chatId, 'blocked', true);
        }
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
    /** The files of `batch` put in the inbox, holding a secret, and there still. */
    #held(batch: Batch): readonly GivenFile[] {
        const inbox = this.#needs.inbox;
        return batch.ids.flatMap(id => {
            const file = inbox.given(inbox.placed(id) ?? '');
            return file !== undefined && file.holdsSecret && !file.removed ? [file] : [];
        });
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
