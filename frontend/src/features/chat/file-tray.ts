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
// a secret has whatever would start the agent wait for the owner's word, till
// they give it or the file is out of the inbox. The broker tells no run of it
// before that word either, and is given it first: what waits goes once it
// answered. So does one the broker never
// said was in, or wasn't. A message waits in its box, or in the outbox, and
// goes by that word; anything else is refused, and asked for again (`stops`).
//
// A file that waits outside the inbox for the owner's yes (#1525) can't be
// reached by any run, so it holds nothing back but the message that's about
// it: the first one after it. That one goes once the owner has answered for
// the file, or without it by their word.
import type { FileSend, FileWord, GivenFile, InboxPort, WaitingFile } from '../../session/inbox.js';
import type { WrittenFor } from '../../session/conversations.js';
import { isStoppable } from '../../session/inbox.js';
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
 * secret; allowed by the owner, which the broker is being told; kept outside
 * the inbox, where no run can reach it, till the owner's yes; or in, while
 * the agent finishes what it's doing. A message sent meanwhile would join that,
 * which isn't told of the files.
 */
export type TrayStage = 'connection' | 'files' | 'secret' | 'telling' | 'yes' | 'answer';
/**
 * Why a message with files didn't go: a file didn't arrive; the connection
 * was lost once one had; the message was changed; the file with a secret was
 * taken out, or let go of; the owner's word on another file is waited for
 * first; the file it was about wasn't given to the agent; it isn't known
 * whether that one was; or it can't be sent now.
 */
export type TrayStop = 'failed' | 'lost' | 'changed' | 'removed' | 'dismissed' | 'asked' | 'ungiven' | 'unconfirmed' | 'blocked';
/** What waits for the owner's word: a message in its box; one in the outbox; the call that's on; or something pressed that starts the agent, which is pressed again. */
export type TrayAsker = 'message' | 'outbox' | 'call' | 'press';
/** Why nothing may start the agent now: the owner's word on a file; the broker isn't told of that word yet; a file still going; or what was missed isn't in yet. */
export type TrayHold = 'secret' | 'telling' | 'files' | 'history';
/** What the tray needs of the app. */
export interface TrayNeeds {
    readonly inbox: InboxPort;
    /** The chats a file may be given in. */
    chats(): readonly string[];
    connected(): boolean;
    /** Whether the app has heard what was said while it wasn't connected. */
    caughtUp(): boolean;
    /** Whether a call is on in the chat. */
    calling(chatId: string): boolean;
    /** Whether the agent is at work on something a message sent now would join. */
    working(chatId: string): boolean;
    /** What's in the chat's message box. */
    draft(chatId: string): string;
    /** The chat's messages that say a file is in that no run is told of yet. */
    untold(chatId: string): readonly string[];
    /** How many of the messages sent from here the broker has taken. */
    taken(chatId: string): number;
    /** Whether a message already sent from the box waits in the outbox. */
    queued(chatId: string): boolean;
    /** The conversation a message sent in the chat now is for. */
    writtenFor(chatId: string): WrittenFor;
    /** Whether a choice of a model is on its way. */
    choosing(): boolean;
    /** Hands the message to the outbox, which says whether it still goes, and empties its box: whether it could. */
    deliver(message: Pick<Batch, 'chatId' | 'text' | 'written' | 'isForChoice'>): boolean;
    /** What waits in the outbox may go on. */
    resume(): void;
    /** Something of the tray's changed. */
    changed(): void;
    /** The tray has looked at everything again. */
    stepped(): void;
    /** A message waits for the owner's word on a file with a secret, or their yes to it. */
    asks(chatId: string): void;
    /** The owner allowed a file, and the broker keeps nothing back of it (`gone`), didn't take the word (`failed`), or hasn't said (`late`); `isAsked`, a question about it is up again. */
    worded(word: Exclude<FileWord, 'told' | 'lost'>, isAsked: boolean): void;
    /** What was sent didn't go, whatever page the owner is on; `hasWords`, a message with it. */
    stopped(why: TrayStop, hasWords: boolean): void;
}
/** A message, and the files it waits for. */
interface Batch {
    readonly chatId: string;
    readonly text: string;
    readonly asker: TrayAsker;
    /** The conversation it's for, as Send was pressed. */
    readonly written: WrittenFor;
    ids: readonly string[];
    stage: TrayStage;
    /** The files the owner was asked about. */
    asked: readonly string[];
    /** The owner has it go without waiting for the agent. */
    isNow: boolean;
    /** The files their yes was asked for. */
    owed: readonly string[];
    /** The owner is asked for it now, and was told so: not while only what came of an answer is waited for. */
    isYesAsked: boolean;
    /** The owner has it go without the files that wait for their yes. */
    isWithout: boolean;
    /** Sent while a choice of a model was on its way, which still is: it's meant for that model, however long it waits here. */
    isForChoice: boolean;
}
/** A file that's in, with no message after it yet. */
interface Kept {
    /** The connection was lost since it came in: how many messages the broker had taken by then. */
    lostAt: number | null;
    /** The owner was told that. */
    isLostSaid: boolean;
}
/** Whether what becomes of `file` isn't settled: it waits, or it isn't known yet what came of the owner's answer. */
const isOpen = (file: WaitingFile): boolean => file.state === 'waits' || file.state === 'unsure';
const isGoing = (send: FileSend): boolean => send.state === 'waiting' || send.state === 'sending';
/** A file the owner's word is waited for on: by its message, or, not known to be in, by its send. With no file, any the app may have missed. */
interface Held {
    readonly id: string;
    readonly file: GivenFile | FileSend | null;
}
/** Whether sending `send` again could work. */
const isAgain = (send: FileSend): boolean => send.state === 'refused' && send.retry;
export class FileTray {
    readonly #needs: TrayNeeds;
    #staged: readonly StagedFile[] = [];
    #batch: Batch | null = null;
    /** The files in with no message after them, by their chat and the message that says so. */
    readonly #kept = new Map<string, Map<string, Kept>>();
    /** The files the owner has the agent told of though they hold a secret, or may: said once of each. */
    readonly #allowed = new Set<string>();
    /** Of those, by the message that says each is in: the ones the broker is being told of, and the ones it answered. */
    readonly #asking = new Set<string>();
    readonly #answered = new Set<string>();
    /** The sends whose end isn't known here yet. */
    readonly #gave = new Set<string>();
    /** The files given here that wait for the owner's yes, or did, with no message after them. */
    readonly #aside = new Set<string>();
    readonly #stops = new Map<string, TrayStop>();
    /** What was in each of those chats' boxes as it was stopped. */
    readonly #words = new Map<string, string>();
    /** The chats where what was stopped had words, not files alone. */
    readonly #wordy = new Set<string>();
    /** Those where it was the owner's own no, said here, that the file wasn't given by. */
    readonly #byNo = new Set<string>();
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
        const batch = this.#batch;
        const send = batch === null || !batch.ids.includes(id) ? undefined : this.sends(batch.chatId).find(each => each.id === id);
        if (batch !== null && send !== undefined && isStoppable(send)) {
            // Its message was about that file too: the owner sends it again without.
            batch.ids = batch.ids.filter(each => each !== id);
            if (batch.text !== '')
                this.#end('dismissed');
        }
        this.#needs.inbox.dismiss(id);
        this.step();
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
        return this.#staged.length > 0 || this.#batch?.asker === 'message' || this.#needs.chats().some(chatId => this.sends(chatId).some(send => isGoing(send) || isAgain(send)));
    }
    /** The chat whose message is on its way with files, or waits for the owner's word, if one is. */
    get chatId(): string | null {
        return this.#batch?.chatId ?? null;
    }
    get isConnected(): boolean {
        return this.#needs.connected();
    }
    /** Where the chat's message and its files are, while they go. */
    stage(chatId: string): TrayStage | null {
        return this.#batch?.chatId === chatId ? this.#batch.stage : null;
    }
    /** Whether the chat's message is on its way, and still in its box: nothing is written there meanwhile. */
    holdsBox(chatId: string): boolean {
        return this.#batch?.chatId === chatId && this.#batch.asker === 'message';
    }
    /** What waits for the owner's word in the chat, if something does. */
    asker(chatId: string): TrayAsker | null {
        return this.#batch?.chatId === chatId && this.#batch.stage === 'secret' ? this.#batch.asker : null;
    }
    /** How many files are beside the chat's message, or on their way with it, or in already. */
    count(chatId: string): number {
        if (this.stage(chatId) === 'answer')
            return Math.max(1, this.#kept.get(chatId)?.size ?? 0);
        const going = this.#batch?.chatId === chatId ? this.#batch.ids.length : 0;
        return Math.max(1, going + this.staged(chatId).length);
    }
    /** The files the chat's message waits for the owner's yes to: none unless it does. */
    awaiting(chatId: string): readonly WaitingFile[] {
        return this.stage(chatId) === 'yes' ? this.#own(chatId).filter(file => file.state === 'waits') : [];
    }
    /** The files its message waits for Hatchling's word on: what came of the owner's answer isn't known yet. */
    unsettled(chatId: string): readonly WaitingFile[] {
        return this.stage(chatId) === 'yes' ? this.#own(chatId).filter(file => file.state === 'unsure') : [];
    }
    /** Whether files are going with words. */
    withWords(chatId: string): boolean {
        return this.#batch?.chatId === chatId && this.#batch.text !== '';
    }
    /** Why the chat's message didn't go, while that still matters. */
    stop(chatId: string): TrayStop | null {
        this.#letGo(chatId);
        const stop = this.#stops.get(chatId) ?? null;
        return stop === 'failed' && !this.sends(chatId).some(send => !isGoing(send)) ? null : stop;
    }
    /** The words in the chat's box are others than those that were stopped, or gone: nothing is said of these. Of files that failed it is, while they're beside the box. */
    #letGo(chatId: string): void {
        const words = this.#words.get(chatId);
        if (words === undefined || this.#needs.draft(chatId) === words)
            return;
        this.#words.delete(chatId);
        this.#wordy.delete(chatId);
        if (['lost', 'ungiven', 'unconfirmed'].includes(this.#stops.get(chatId) ?? ''))
            this.#stops.delete(chatId);
    }
    /** The chats with words in their box that didn't go, for a reason the owner didn't give here: a file wasn't given, or it isn't known whether it was, or the connection was lost. */
    unsent(): readonly {
        readonly chatId: string;
        readonly why: 'failed' | 'lost' | 'ungiven' | 'unconfirmed';
    }[] {
        return this.#needs.chats().flatMap(chatId => {
            const why = this.stop(chatId);
            return (why === 'failed' || why === 'lost' || why === 'unconfirmed' || (why === 'ungiven' && !this.#byNo.has(chatId))) && this.#wordy.has(chatId) && this.#needs.draft(chatId) !== '' ? [{ chatId, why }] : [];
        });
    }
    /** The files the chat's message waits for the owner's word on: none unless it does. */
    secrets(chatId: string): readonly GivenFile[] {
        return this.stage(chatId) === 'secret' ? this.#held(chatId).flatMap(({ file }) => file !== null && 'placedAs' in file ? [file] : []) : [];
    }
    /** The files it waits for that word on because nobody knows whether they're in: none unless it does. */
    unsure(chatId: string): readonly FileSend[] {
        return this.stage(chatId) === 'secret' ? this.#held(chatId).flatMap(({ file }) => file === null || 'placedAs' in file ? [] : [file]) : [];
    }
    /** Whether it waits for that word because the app may not know of every file that's in. */
    mayMiss(chatId: string): boolean {
        return this.stage(chatId) === 'secret' && this.#held(chatId).some(({ file }) => file === null);
    }
    /** The chat whose files matter to a run in the chat `chatId`: the one that takes files. A run in another isn't told of them, but they're in the agent's own computer, which it uses too (WO-078). */
    #home(chatId: string): string {
        return this.#needs.inbox.takes(chatId) ? chatId : this.#needs.chats()[0] ?? chatId;
    }
    /** Why nothing may start the agent in the chat now, if there's a reason. */
    waits(chatId: string): TrayHold | null {
        this.#look();
        // Until what was missed is in, a file told again may have been told to the agent long ago.
        if (!this.#needs.caughtUp())
            return 'history';
        if (this.#held(this.#home(chatId)).length > 0)
            return 'secret';
        if (this.#unanswered(this.#home(chatId)).length > 0)
            return 'telling';
        return this.sends(chatId).some(isGoing) ? 'files' : null;
    }
    /**
     * Something other than a message in its box or the outbox would start the
     * agent: why it may not now. The owner is asked where their word is what
     * it waits for. A call that's on (`isSound`) is kept from that alone.
     */
    stops(chatId: string, isSound: boolean): TrayHold | null {
        const why = this.waits(chatId);
        if (isSound)
            return this.#held(this.#home(chatId)).length > 0 ? 'secret' : this.#unanswered(this.#home(chatId)).length > 0 ? 'telling' : null;
        if (why === 'secret' && this.#batch === null)
            this.#question(this.#home(chatId), 'press');
        return why;
    }
    /** Sends the chat's files, then `text`: false when nothing is waited for, and the message is to go by itself. */
    send(chatId: string, text: string): boolean {
        // One in a chat that takes no files waits in the outbox, if it has to.
        if (!this.#needs.inbox.takes(chatId))
            return false;
        if (this.holdsBox(chatId))
            return true;
        this.#stops.delete(chatId);
        const hasFiles = this.hasFiles(chatId) || this.sends(chatId).some(isGoing);
        // What was pressed waits no longer: the message is what's asked about. Nor does what was allowed: that goes on by itself.
        if (this.#batch?.asker === 'press' || (this.#batch?.stage === 'telling' && this.#batch.asker !== 'message'))
            this.#batch = null;
        // It goes after the one in the outbox, which waits for the owner's word, and so then does this.
        if (!hasFiles && (text === '' || this.stage(chatId) !== null || !this.#isWaitedFor(chatId)))
            return false;
        // One message with files at a time, for the whole app.
        if (this.#batch !== null) {
            this.#stopped(chatId, this.#batch.stage === 'secret' || this.#batch.stage === 'yes' ? 'asked' : 'blocked', text !== '');
            return true;
        }
        this.#batch = { chatId, text, asker: 'message', written: this.#needs.writtenFor(chatId), ids: [], stage: 'connection', asked: [], isNow: false, owed: [], isYesAsked: false, isWithout: false, isForChoice: this.#needs.choosing() };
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
    /** The message goes without the files that wait for the owner's yes: they wait on. */
    without(): void {
        if (this.#batch?.stage !== 'yes')
            return;
        this.#batch.isWithout = true;
        this.step();
    }
    /** What waits goes though a file holds a secret, or may: said of each one asked about, whatever becomes of this message. */
    anyway(): void {
        const batch = this.#batch;
        if (batch?.stage !== 'secret')
            return;
        for (const { id } of this.#held(batch.chatId))
            this.#allowed.add(id);
        batch.stage = 'files';
        this.step();
        this.#needs.changed();
    }
    /** The owner holds the message back: files that aren't in are beside it again, unless one's end was asked for. One in the outbox is held back there, and a call by ending it. */
    hold(): void {
        if (this.#batch === null || this.#batch.asker === 'outbox')
            return;
        this.#takeBack();
        // Something else may wait for the same word, as a call that's on does.
        this.step();
        this.#needs.changed();
    }
    /** The choice of a model that was on its way is settled. Not taken, a message sent for it isn't sent: it's still in its box, and its files that aren't in are beside it again. That message, then. */
    choiceEnded(isTaken: boolean): {
        readonly chatId: string;
        readonly text: string;
    } | null {
        const batch = this.#batch;
        if (batch?.isForChoice !== true)
            return null;
        batch.isForChoice = false;
        return isTaken ? null : this.#back(batch);
    }
    /** New is pressed in the chat: a message still in its box was written before it, and isn't sent. That message, then. */
    newAsked(chatId: string): Pick<Batch, 'chatId' | 'text'> | null {
        return this.#batch === null || !this.holdsBox(chatId) ? null : this.#back(this.#batch);
    }
    /** Words are about to be put in the chat's box: what's on its way from there isn't sent, or it would be another message. Whether something was. */
    makeRoom(chatId: string): boolean {
        if (!this.holdsBox(chatId))
            return false;
        this.hold();
        return true;
    }
    /** Files alone start nothing: they go on. */
    #back(batch: Batch): Batch | null {
        if (batch.text === '')
            return null;
        this.hold();
        return batch;
    }
    /** Goes on, if it can: asked each time the app hears anything. */
    step(): void {
        this.#look();
        this.#tell();
        for (const chatId of this.#stops.keys())
            this.#letGo(chatId);
        const batch = this.#batch;
        if (batch?.asker === 'message')
            this.#step(batch);
        else if (batch !== null)
            this.#stepOther(batch);
        if (this.#batch === null)
            this.#watch();
        // What waited in the outbox for a file still going, or for what was missed, goes on.
        if (this.#needs.chats().some(chatId => this.#needs.queued(chatId) && this.waits(chatId) === null))
            this.#needs.resume();
        this.#needs.stepped();
    }
    #step(batch: Batch): void {
        const { chatId, text } = batch;
        if (this.#needs.draft(chatId) !== text) {
            this.#end('changed');
            return;
        }
        if (batch.stage === 'connection') {
            if (!this.#needs.connected() || !this.#needs.caughtUp())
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
        else if (batch.stage === 'secret' && this.#isGone(batch) !== null)
            this.#end(this.#isGone(batch) ?? 'removed');
        else if (!batch.isWithout && this.#own(chatId).length > 0)
            this.#askYes(batch, this.#own(chatId));
        else if (this.#unanswered(chatId).length > 0)
            this.#at(batch, 'telling');
        else if (!batch.isNow && (this.#kept.get(chatId)?.size ?? 0) > 0 && this.#needs.working(chatId))
            this.#at(batch, 'answer');
        else {
            this.#done();
            if (!this.#needs.deliver(batch))
                this.#stopped(chatId, 'blocked', true);
            else
                for (const file of this.#own(chatId))
                    this.#aside.delete(file.id);
        }
    }
    /** A message in the outbox, and a call that's on, wait for the owner's word as a message in its box does. */
    #watch(): void {
        const chatId = this.#needs.connected() ? this.#needs.chats().find(each => this.waits(each) === 'secret' && this.#isWaiting(each)) : undefined;
        if (chatId !== undefined)
            this.#question(chatId, this.#needs.queued(chatId) ? 'outbox' : 'call');
    }
    #isWaiting(chatId: string): boolean {
        return this.#needs.queued(chatId) || this.#needs.calling(chatId);
    }
    #question(chatId: string, asker: TrayAsker): void {
        this.#batch = { chatId, text: '', asker, written: this.#needs.writtenFor(chatId), ids: [], stage: 'files', asked: [], isNow: false, owed: [], isYesAsked: false, isWithout: false, isForChoice: false };
        this.#ask(this.#batch);
    }
    #stepOther(batch: Batch): void {
        if (this.#held(batch.chatId).length > 0 && (batch.asker === 'press' || this.#isWaiting(batch.chatId)))
            this.#ask(batch);
        else if (this.#unanswered(batch.chatId).length > 0)
            this.#at(batch, 'telling');
        else
            this.#done();
    }
    /** The files of the chat with no message after them that aren't in the inbox by the owner's yes, as far as is known, whether it's still waited for or not. */
    #own(chatId: string): readonly WaitingFile[] {
        return [...this.#aside].flatMap(id => this.#needs.inbox.held(id) ?? []).filter(file => file.chatId === chatId);
    }
    /** Waits for the owner's yes to those of `files` that wait, and for what came of it where that isn't known yet. With each settled, and one of them not given, the message isn't sent: it was about that one too. That it wasn't is said only where the broker said so of all of them. */
    #askYes(batch: Batch, files: readonly WaitingFile[]): void {
        if (files.some(isOpen)) {
            batch.owed = [...new Set([...batch.owed, ...files.map(file => file.id)])];
            this.#at(batch, 'yes');
            const isAsked = files.some(file => file.state === 'waits');
            const isNew = isAsked && !batch.isYesAsked;
            batch.isYesAsked = isAsked;
            if (isNew)
                this.#needs.asks(batch.chatId);
            return;
        }
        if (files.every(file => file.answered === false))
            this.#byNo.add(batch.chatId);
        else
            this.#byNo.delete(batch.chatId);
        // Sent again, it goes: they're no longer what a new message is about (`#look`).
        this.#end(files.every(file => file.state === 'let_go') ? 'ungiven' : 'unconfirmed');
    }
    /** The files with a secret the owner allowed, not yet told of, that the broker hasn't answered for: it takes that word before anything that starts a run. */
    #unanswered(chatId: string): readonly string[] {
        return [...this.#kept.get(chatId)?.keys() ?? []].filter(id => this.#allowed.has(id) && !this.#answered.has(id) && this.#isDoubtful(this.#needs.inbox.given(id)));
    }
    /** Whether `file` is in with a secret the owner hasn't said yes to. */
    #isDoubtful(file: GivenFile | undefined): boolean {
        return file !== undefined && file.holdsSecret && file.hasYes !== true && !file.removed;
    }
    /** Has the broker told of each of those, once a connection, till it answers: the owner's word stands when one was gone before that. */
    #tell(): void {
        if (!this.#needs.connected()) {
            this.#asking.clear();
            return;
        }
        for (const id of this.#needs.chats().flatMap(chatId => this.#unanswered(chatId)))
            if (!this.#asking.has(id)) {
                this.#asking.add(id);
                void this.#needs.inbox.tell(id, word => this.#worded(id, word)).then(word => this.#worded(id, word));
            }
    }
    #worded(id: string, word: FileWord): void {
        const { inbox } = this.#needs;
        // Said twice, as when the first answer came late: that one settled it.
        if (this.#answered.has(id))
            return;
        // One lost with its connection is said again on the next, not on this one.
        if (word !== 'lost')
            this.#asking.delete(id);
        // An answer that came late settles what the owner was asked again.
        if (word === 'told' || word === 'gone') {
            this.#answered.add(id);
            this.#allowed.add(id);
        }
        // The broker keeps it back still, or may, so the owner is asked again: by either of its names.
        if (word === 'failed' || word === 'late')
            for (const allowed of [...this.#allowed])
                if (allowed === id || inbox.placed(allowed) === id)
                    this.#allowed.delete(allowed);
        this.step();
        // One taken out meanwhile is nothing to be told of. What asked may be over, as a call is, and then nothing is asked now.
        if (word !== 'told' && word !== 'lost' && inbox.given(id)?.removed === false)
            this.#needs.worded(word, this.#batch?.stage === 'secret');
        this.#needs.changed();
    }
    /** Looks again at which files are in with no message after them. */
    #look(): void {
        const { inbox } = this.#needs;
        const isConnected = this.#needs.connected();
        // A file allowed before it was known to be in is the same file since.
        for (const id of [...this.#allowed]) {
            const placed = inbox.placed(id);
            if (placed !== undefined)
                this.#allowed.add(placed);
        }
        for (const id of [...this.#gave]) {
            const said = inbox.placed(id);
            if (said !== undefined && this.#gave.delete(id) && inbox.held(said) !== undefined)
                this.#aside.add(said);
        }
        // One settled before a message was about it stops none, and one that's in is no longer aside.
        const about = [...this.#batch?.owed ?? [], ...this.#batch?.ids.map(id => inbox.placed(id)) ?? []];
        for (const id of [...this.#aside]) {
            const file = inbox.held(id);
            if (file === undefined || file.state === 'given' || (!isOpen(file) && !about.includes(id)))
                this.#aside.delete(id);
        }
        for (const chatId of this.#needs.chats()) {
            const all = this.#kept.get(chatId) ?? new Map<string, Kept>();
            this.#kept.set(chatId, all);
            const going = this.#batch?.chatId === chatId ? this.#batch.ids.flatMap(id => inbox.placed(id) ?? []) : [];
            const untold = new Set([...this.#needs.untold(chatId), ...going]);
            for (const id of untold)
                if (!all.has(id))
                    all.set(id, { lostAt: null, isLostSaid: false });
            const taken = this.#needs.taken(chatId);
            for (const [id, kept] of all) {
                // After a loss the chat is told again from its start, so what follows the file there says nothing: only a message sent since does.
                const isTold = kept.lostAt === null ? !untold.has(id) : taken > kept.lostAt;
                // By the broker's answer alone, as its own event is late or lost, it's in as well.
                if (isTold || (inbox.given(id)?.removed !== false && inbox.held(id)?.state !== 'given'))
                    all.delete(id);
                else if (!isConnected)
                    kept.lostAt ??= taken;
            }
        }
    }
    /** The files in the chat's inbox that hold a secret, with no message after them, and those that may be in it, each unless the owner allowed it. */
    #held(chatId: string): readonly Held[] {
        const secret = [...this.#kept.get(chatId)?.keys() ?? []].flatMap((id): Held[] => {
            const file = this.#needs.inbox.given(id);
            return file !== undefined && this.#isDoubtful(file) ? [{ id, file }] : [];
        });
        const unsure = this.sends(chatId).filter(send => send.state === 'unknown').map((file): Held => ({ id: file.id, file }));
        const missed = this.#needs.inbox.missed();
        const all = missed === null ? [] : [{ id: missed, file: null }];
        return [...secret, ...unsure, ...all].filter(held => !this.#allowed.has(held.id));
    }
    /** Whether a message alone has something to wait for: the owner's word, their being told of a loss, or a run that isn't told of what's in. */
    #isWaitedFor(chatId: string): boolean {
        this.#look();
        if (this.#held(chatId).length > 0 || this.#own(chatId).length > 0)
            return true;
        const kept = [...this.#kept.get(chatId)?.values() ?? []];
        return kept.some(one => one.lostAt !== null && !one.isLostSaid) || (kept.length > 0 && this.#needs.working(chatId));
    }
    /** Whether a file the owner was asked about was taken out of the inbox, or its card away, rather than allowed. */
    #isGone(batch: Batch): TrayStop | null {
        const { inbox } = this.#needs;
        const asked = batch.asked.filter(id => !this.#allowed.has(id));
        if (asked.some(id => inbox.given(id)?.removed === true))
            return 'removed';
        return asked.some(id => inbox.given(id) === undefined && inbox.placed(id) === undefined) ? 'dismissed' : null;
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
        for (const id of batch.ids)
            this.#gave.add(id);
        this.#batch = batch;
    }
    /** Waits for the owner's word on every file held. */
    #ask(batch: Batch): void {
        batch.asked = [...new Set([...batch.asked, ...this.#held(batch.chatId).flatMap(held => held.file === null ? [] : [held.id])])];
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
    /** The files of the message on its way that aren't in are beside it again. */
    #takeBack(): void {
        const batch = this.#batch;
        this.#batch = null;
        if (batch === null)
            return;
        // The last first: with one let go of the next would begin, and Hatchling hear its name.
        const back = batch.ids.toReversed().flatMap(id => this.#needs.inbox.takeBack(id) ?? []).toReversed();
        this.#staged = [...this.#staged, ...back.map(file => ({ id: `staged-${++this.#serial}`, chatId: batch.chatId, name: file.name, bytes: file.size, file }))];
    }
    #end(why: TrayStop): void {
        const batch = this.#batch;
        this.#takeBack();
        if (batch !== null)
            this.#stopped(batch.chatId, why, batch.text !== '');
    }
    #stopped(chatId: string, why: TrayStop, hasWords: boolean): void {
        this.#stops.set(chatId, why);
        this.#words.set(chatId, this.#needs.draft(chatId));
        if (hasWords)
            this.#wordy.add(chatId);
        else
            this.#wordy.delete(chatId);
        this.#needs.changed();
        this.#needs.stopped(why, hasWords);
    }
}
