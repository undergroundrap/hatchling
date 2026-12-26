import { Conversations } from '../../session/conversations.js';
import type { NewAsked, WrittenFor } from '../../session/conversations.js';
import type { ProtocolAdapter } from '../../protocol/models.js';
import type { ChatSharing } from '../../session/side-chats.js';
import type { ChatSendCommand, ChatSessionPort, ConnectionState, DeliveryOutcome, HistoryState, PendingPhase, ReliabilityScenario, SavedDraft, SavedSend } from '../../session/chat-session.js';
export interface OutboxItem {
    readonly id: string;
    readonly batchId: string;
    readonly command: ChatSendCommand;
    phase: PendingPhase | 'accepted';
    detail: string;
    messageId: string | null;
    /** When the broker took it, by this computer's clock. */
    acceptedAt?: number;
    checking: boolean;
    generation: number;
    /** Sent while a choice of a model was on its way: it's meant for that model. */
    isForChoice?: boolean;
    /** The conversation it's for: said of all but what's from before a reload, until the owner has that go. */
    written?: WrittenFor;
    /** What its side chat was shown to share as the owner sent it: kept over a reload, and sent with it (WO-082). */
    shares?: ChatSharing | null;
    /** It waited for a choice of a model, for its files or for the connection: another conversation may be open by now. */
    hasWaited?: boolean;
}
/** What's taken out of a chat's outbox for its message box, and why. */
export interface SentBack {
    readonly chatId: string;
    readonly text: string;
    readonly files: readonly string[];
    readonly why: string;
}
/** What's in `items`, for the message box: their words, and the files with them. */
export function boxed(items: readonly Readonly<OutboxItem>[]): {
    text: string;
    files: string[];
} {
    return { text: items.flatMap(({ command }) => command.type === 'chat.send' ? [command.text] : []).join('\n\n'), files: items.flatMap(({ command }) => command.type === 'chat.attach' ? [command.artifactId] : []) };
}
/** What's known of a chat's messages: they're here, on their way, not here as there's no connection to have them over, or couldn't be read. */
export type MessagesStanding = 'read' | 'loading' | 'away' | 'failed';
const readyHistory: HistoryState = { phase: 'ready', hasCache: true, detail: '' };
const unknownDetail = 'Delivery is not confirmed. It may have arrived, so it will not be sent again automatically.';
/** View-owned outbox. Only adapter receipts can establish acceptance or safe rejection.
 * Serial per chat, independent across chats; never retry a dispatched unknown automatically. */
export class ChatDelivery {
    readonly port: ChatSessionPort | undefined;
    /** Whether what's queued in a chat waits: for a file on its way to the agent, or the owner's word on one that's there (#612). */
    waits: (chatId: string) => boolean = () => false;
    /** Whether a choice of a model is on its way: what's queued waits for it, in every chat (`model-wait.ts`). */
    choosing: () => boolean = () => false;
    /** Settles a message sent for a choice of a model that's still in its box, waiting for its files: the one that isn't sent now. */
    boxEnded: (isTaken: boolean) => Pick<SentBack, 'chatId' | 'text'> | null = () => null;
    /** What a side chat is shown to share: null of the main chat, and in the demo. */
    sharing: (chatId: string) => ChatSharing | null = () => null;
    /** Puts what waited and isn't sent after all back in its box. */
    returned: (back: readonly SentBack[]) => void = () => undefined;
    private readonly conversations: Conversations;
    private readonly items: OutboxItem[] = [];
    private readonly drafts = new Map<string, SavedDraft>();
    private readonly active = new Set<string>();
    private readonly watchdogs = new Map<string, ReturnType<typeof setTimeout>>();
    private readonly unlisten: (() => void) | undefined;
    private readonly listeners = new Set<() => void>();
    private disposed = false;
    private serial = 0;
    private readonly prefix = `outbox-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
    private pausedAfterRestore = false;
    private reconnecting = false;
    private connectionError = '';
    private readonly historyRequests = new Set<string>();
    private readonly historyDeadlines = new Map<string, ReturnType<typeof setTimeout>>();
    private readonly historyErrors = new Map<string, string>();
    private persisted = false;
    constructor(private readonly adapter: ProtocolAdapter & {
        readonly chatSession?: ChatSessionPort;
    }, private readonly changed: () => void, private readonly timeoutMs = 12000, private readonly streamed: () => void = changed) {
        this.port = adapter.chatSession;
        this.conversations = new Conversations(() => adapter.getSnapshot().messages, () => this.port?.isAllIn === undefined || this.port.isAllIn());
        let recovery;
        try {
            recovery = this.port?.loadRecovery?.();
        }
        catch { /* Optional storage must not block startup. */ }
        if (recovery) {
            for (const draft of recovery.drafts)
                this.drafts.set(draft.chatId, draft);
            for (const saved of recovery.outbox)
                this.items.push({ ...saved, phase: saved.phase === 'sending' ? 'unconfirmed' : saved.phase, detail: saved.phase === 'sending' ? unknownDetail : saved.detail, messageId: null, checking: false, generation: 0 });
            this.pausedAfterRestore = this.items.some(item => item.phase === 'queued');
            this.persisted = true;
        }
        this.unlisten = this.port?.subscribe(() => {
            this.conversations.heard();
            if (this.port?.getSnapshot().connection.kind === 'ready')
                this.connectionError = '';
            else
                for (const item of this.items)
                    item.hasWaited ||= item.phase === 'queued';
            for (const [chatId, history] of Object.entries(this.port?.getSnapshot().histories ?? {}))
                if (history.phase === 'ready')
                    this.historyErrors.delete(chatId);
            this.observeHistory();
            this.publish(this.streamed);
            this.pump();
        });
        this.observeHistory();
    }
    /** Never by whether the browser is online: Hatchling is on the same computer, and needs no internet (#1417). */
    get connection(): ConnectionState {
        if (this.reconnecting)
            return { kind: 'reconnecting', detail: 'Checking the connection. Your draft stays here.' };
        if (this.connectionError)
            return { kind: 'unavailable', detail: this.connectionError };
        return this.port?.getSnapshot().connection ?? { kind: 'ready', detail: '' };
    }
    history(chatId: string): HistoryState {
        const history = this.port?.getSnapshot().histories[chatId] ?? readyHistory;
        if (this.historyRequests.has(chatId))
            return { ...history, phase: 'loading' };
        const error = this.historyErrors.get(chatId);
        return error ? { ...history, phase: 'error', detail: error } : history;
    }
    /** Whether the app has all that was kept while it was away: until then the broker is asked to start nothing. */
    get isCaughtUp(): boolean { return this.port?.caughtUp?.() !== false; }
    /** Where the messages of `chatId` stand: only one that's `read` and has none is empty. */
    standing(chatId: string): MessagesStanding {
        const { phase } = this.history(chatId);
        if (phase !== 'ready')
            return phase === 'loading' ? 'loading' : 'failed';
        if (this.isCaughtUp)
            return 'read';
        // One that's opening may be there in a moment.
        return ['ready', 'reconnecting'].includes(this.connection.kind) ? 'loading' : 'away';
    }
    get restoredQueue(): boolean { return this.pausedAfterRestore; }
    get recoveryAvailable(): boolean { return this.persisted; }
    get hasUnsent(): boolean { return this.items.some(item => item.phase !== 'accepted'); }
    get hasDrafts(): boolean { return [...this.drafts.values()].some(draft => draft.text.trim() || draft.attachments.length); }
    savedDrafts(): readonly SavedDraft[] { return [...this.drafts.values()]; }
    saveDraft(chatId: string, text: string, attachments: readonly string[]): void {
        const previous = this.drafts.get(chatId);
        if (previous?.text === text && previous.attachments.length === attachments.length && previous.attachments.every((id, index) => id === attachments[index]))
            return;
        if (!text && attachments.length === 0)
            this.drafts.delete(chatId);
        else
            this.drafts.set(chatId, { chatId, text, attachments: [...attachments] });
        this.persist();
    }
    entries(chatId: string): readonly Readonly<OutboxItem>[] { return this.items.filter(item => item.command.chatId === chatId); }
    visibleEntries(chatId: string): readonly Readonly<OutboxItem>[] {
        const messages = this.adapter.getSnapshot().messages;
        return this.entries(chatId).filter(item => item.phase !== 'accepted' || !item.messageId || !messages.some(message => message.id === item.messageId));
    }
    receipt(messageId: string): boolean { return this.items.some(item => item.phase === 'accepted' && item.messageId === messageId); }
    count(chatId: string): number { return this.entries(chatId).filter(item => item.phase !== 'accepted').length; }
    /** The messages of the chat not known to have arrived: those that weren't sent, and those that may have arrived all the same, on their way or not confirmed. */
    left(chatId: string): Readonly<Record<'unsent' | 'unsure', readonly Readonly<OutboxItem>[]>> {
        const isUnsure = (item: Readonly<OutboxItem>): boolean => item.phase === 'sending' || item.phase === 'unconfirmed';
        const left = this.entries(chatId).filter(item => item.phase !== 'accepted');
        return { unsent: left.filter(item => !isUnsure(item)), unsure: left.filter(isUnsure) };
    }
    attention(chatId: string): boolean { return this.entries(chatId).some(item => ['failed', 'unconfirmed'].includes(item.phase)); }
    blockedReason(chatId: string): string {
        const chat = this.adapter.getSnapshot().chats.find(item => item.id === chatId);
        if (!chat)
            return 'This conversation is no longer available.';
        if (chat.channelId)
            return 'Reply in the connected messaging app.';
        if (chat.archived)
            return 'Restore this chat before sending a message.';
        if (this.connection.kind === 'locked')
            return 'Unlock Hatchling to send. You can keep writing your draft.';
        if (this.connection.kind === 'sign-in-required')
            return 'Reconnect your session to send. You can keep writing your draft.';
        if (this.history(chatId).phase !== 'ready')
            return 'Your draft is kept. Load the conversation before sending.';
        if (this.items.filter(item => item.phase !== 'accepted').length >= 30)
            return 'Your outbox is full. Resolve or remove an unsent message first.';
        return '';
    }
    /** `waited`: said of one that waited for its files: the conversation it's for, and whether it was sent while a choice of a model was on its way that still is. */
    enqueue(chatId: string, text: string, attachments: readonly string[], avatarAccent?: string, waited?: Required<Pick<OutboxItem, 'written' | 'isForChoice'>>): boolean {
        const clean = text.trim();
        if ((!clean && attachments.length === 0) || this.blockedReason(chatId))
            return false;
        const commands: ChatSendCommand[] = [];
        if (clean)
            commands.push({ type: 'chat.send', chatId, text: clean });
        for (const artifactId of [...new Set(attachments)])
            commands.push({ type: 'chat.attach', chatId, artifactId, ...(avatarAccent ? { avatarAccent } : {}) });
        if (this.items.filter(item => item.phase !== 'accepted').length + commands.length > 30)
            return false;
        const batchId = `${this.prefix}-${++this.serial}`;
        const { written, isForChoice } = waited ?? { written: this.writtenFor(chatId), isForChoice: this.choosing() };
        for (const [index, command] of commands.entries())
            this.items.push({ id: `${batchId}-${index}`, batchId, command, phase: 'queued', detail: '', messageId: null, checking: false, generation: 0, isForChoice, written, shares: written?.shares ?? null, hasWaited: waited !== undefined || this.connection.kind !== 'ready' });
        this.publish();
        queueMicrotask(() => this.pump());
        return true;
    }
    resumeRecovered(): void {
        this.pausedAfterRestore = false;
        for (const item of this.items)
            this.sendNow(item);
        this.publish();
        this.pump();
    }
    /** The conversation a message sent in the chat now is for. */
    writtenFor(chatId: string): WrittenFor { return { ...this.conversations.writtenFor(chatId), shares: this.sharing(chatId) }; }
    /** The owner sends `item` anew: it's for what's chosen, and open, now. Its words were written in the chat as that was then: one that was separate and shares now gives them back, with why (WO-082). */
    private sendNow(item: OutboxItem): void {
        item.isForChoice = this.choosing();
        item.written = this.writtenFor(item.command.chatId);
        item.shares ??= item.written.shares ?? null;
        item.hasWaited = false;
    }
    /** A choice of a model is settled: what waited for it goes on, where it still fits. Not taken (`why`), what was sent for it is taken out, and returned. */
    choiceEnded(why: string | null): SentBack[] {
        const refused = new Map<OutboxItem, string>();
        for (const item of this.items) {
            if (item.phase === 'queued' && item.isForChoice === true && why !== null)
                refused.set(item, why);
            item.isForChoice = false;
            item.hasWaited = true;
        }
        this.sync();
        return this.takeOut(refused);
    }
    /** New is pressed in the chat, and Hatchling is asked at once: what still waits here was written before it, and is taken out for its box, with `why`. What's from before a reload waits for the owner anyway. The answer is put in `asked`. */
    newAsked(chatId: string, why: string): {
        readonly asked: NewAsked;
        readonly back: SentBack[];
    } {
        const asked = this.conversations.ask(chatId);
        const waiting = this.pausedAfterRestore ? [] : this.items.filter(item => item.command.chatId === chatId && item.phase === 'queued');
        return { asked, back: this.takeOut(new Map(waiting.map(item => [item, why]))) };
    }
    /** Takes `all` out of the outbox, each for its reason: by chat, in order. What's for a chat that isn't there has no box to go back to, so it stays here, unsent: the owner is given it once the page lets go of that chat. */
    private takeOut(all: ReadonlyMap<OutboxItem, string>): SentBack[] {
        const back = new Map([...all].filter(([item]) => this.isThere(item.command.chatId)));
        for (const [item, why] of all) {
            if (back.has(item)) {
                this.items.splice(this.items.indexOf(item), 1);
                continue;
            }
            item.phase = 'failed';
            item.detail = `Unsent: ${why}`;
        }
        if (all.size > 0)
            this.publish();
        return [...new Set([...back.keys()].map(item => item.command.chatId))].map(chatId => {
            const own = [...back].filter(([item]) => item.command.chatId === chatId);
            return { chatId, why: [...new Set(own.map(([, why]) => why))].join(' Also: '), ...boxed(own.map(([item]) => item)) };
        });
    }
    sync(): void { queueMicrotask(() => this.pump()); }
    retry(id: string): void {
        const item = this.items.find(entry => entry.id === id);
        if (!item || item.phase !== 'failed')
            return;
        item.phase = 'queued';
        this.sendNow(item);
        item.detail = '';
        item.generation++;
        this.publish();
        this.pump();
    }
    /** Removal/editing is safe only before dispatch or after an explicit rejection. */
    remove(id: string): Readonly<OutboxItem> | null {
        const index = this.items.findIndex(item => item.id === id);
        const item = this.items[index];
        if (!item || !['queued', 'failed'].includes(item.phase))
            return null;
        this.items.splice(index, 1);
        this.publish();
        this.pump();
        return item;
    }
    /** The chat `chatId` was deleted: nothing more is sent to it, and what waited goes. What becomes of one on its way says nothing any more. */
    drop(chatId: string): void {
        const gone = this.entries(chatId);
        if (gone.length === 0 && !this.drafts.has(chatId))
            return;
        for (const item of this.items.filter(entry => entry.command.chatId === chatId)) {
            item.generation++;
            clearTimeout(this.watchdogs.get(item.id));
            this.watchdogs.delete(item.id);
            this.items.splice(this.items.indexOf(item), 1);
        }
        this.active.delete(chatId);
        this.drafts.delete(chatId);
        this.persist();
    }
    /** Editing a failed/queued bubble also holds its remaining files, never accepted parts. A chat that was just deleted has no box to edit it in. */
    edit(id: string): readonly Readonly<OutboxItem>[] {
        const item = this.items.find(entry => entry.id === id);
        if (!item || !['queued', 'failed'].includes(item.phase) || !this.isThere(item.command.chatId))
            return [];
        const editable = this.items.filter(entry => entry.batchId === item.batchId && ['queued', 'failed'].includes(entry.phase));
        for (const entry of editable)
            this.items.splice(this.items.indexOf(entry), 1);
        this.publish();
        this.pump();
        return editable;
    }
    /** An explicit local dismissal is not cancellation, rejection, or evidence of delivery. */
    dismissUnconfirmed(id: string): boolean {
        const index = this.items.findIndex(entry => entry.id === id);
        const item = this.items[index];
        if (!item || item.phase !== 'unconfirmed' || item.checking)
            return false;
        this.items.splice(index, 1);
        this.publish();
        this.pump();
        return true;
    }
    async check(id: string): Promise<void> {
        const item = this.items.find(entry => entry.id === id);
        if (!item || item.phase !== 'unconfirmed' || item.checking || !this.port)
            return;
        item.checking = true;
        this.publish();
        const generation = item.generation;
        let timer: ReturnType<typeof setTimeout> | undefined;
        try {
            const outcome = await Promise.race([
                this.port.checkDelivery(id),
                new Promise<DeliveryOutcome>(resolve => { timer = setTimeout(() => resolve({ state: 'unknown', detail: 'Status is still unavailable. Nothing has been resent.' }), this.timeoutMs); }),
            ]);
            if (!this.disposed && item.generation === generation)
                this.settle(item, outcome);
        }
        catch {
            if (!this.disposed && !['accepted'].includes(item.phase))
                item.detail = 'Status could not be checked. Nothing has been resent.';
        }
        finally {
            clearTimeout(timer);
            item.checking = false;
            if (!this.disposed) {
                this.publish();
                this.pump();
            }
        }
    }
    async retryHistory(chatId: string): Promise<void> {
        if (!this.port || this.history(chatId).phase === 'loading' || this.historyRequests.has(chatId))
            return;
        clearTimeout(this.historyDeadlines.get(chatId));
        this.historyDeadlines.delete(chatId);
        this.historyRequests.add(chatId);
        this.historyErrors.delete(chatId);
        this.publish();
        let timer: ReturnType<typeof setTimeout> | undefined;
        try {
            await Promise.race([
                this.port.retryHistory(chatId),
                new Promise<never>((_, reject) => { timer = setTimeout(() => reject(new Error('History request timed out.')), this.timeoutMs); }),
            ]);
        }
        catch {
            this.historyErrors.set(chatId, 'The conversation could not be loaded. Your draft and visible messages are kept.');
        }
        finally {
            clearTimeout(timer);
            this.historyRequests.delete(chatId);
            if (!this.disposed) {
                this.publish();
                this.pump();
            }
        }
    }
    async reconnect(): Promise<void> {
        if (!this.port || this.reconnecting)
            return;
        this.reconnecting = true;
        this.connectionError = '';
        this.publish();
        let timer: ReturnType<typeof setTimeout> | undefined;
        try {
            await Promise.race([
                this.port.reconnect(),
                new Promise<never>((_, reject) => { timer = setTimeout(() => reject(new Error('Connection check timed out.')), this.timeoutMs); }),
            ]);
        }
        catch {
            this.connectionError = 'The service is still unavailable. Your messages are kept; try reconnecting again.';
        }
        finally {
            clearTimeout(timer);
            this.reconnecting = false;
            if (!this.disposed) {
                this.publish();
                this.pump();
            }
        }
    }
    preview(scenario: ReliabilityScenario, chatId: string): void {
        if (this.adapter.mode !== 'scripted')
            return;
        this.connectionError = '';
        this.historyErrors.clear();
        this.port?.preview?.(scenario, chatId);
    }
    private pump(): void {
        if (this.disposed || this.pausedAfterRestore || this.connection.kind !== 'ready' || this.choosing())
            return;
        const chats = new Set(this.items.filter(item => item.phase !== 'accepted').map(item => item.command.chatId));
        for (const chatId of chats) {
            if (this.active.has(chatId) || this.blockedReasonForDispatch(chatId))
                continue;
            const next = this.items.find(item => item.command.chatId === chatId && item.phase !== 'accepted');
            if (next?.phase === 'queued' && !this.waits(chatId) && this.fits(next))
                void this.dispatch(next);
        }
    }
    /** Whether `next`, up to be sent, still may be. One that waited and mayn't is back in its box, and so is what's behind it that mayn't either. */
    private fits(next: OutboxItem): boolean {
        const { chatId } = next.command;
        const back = new Map<OutboxItem, string>();
        for (const item of this.items) {
            if (item.command.chatId !== chatId || item.phase !== 'queued' || item.hasWaited !== true || item.written === undefined)
                continue;
            const fit = this.conversations.fit(chatId, item.written);
            if (fit === 'waits')
                return false;
            if (fit !== 'goes')
                back.set(item, fit.why);
        }
        if (back.size === 0)
            return true;
        this.returned(this.takeOut(back));
        this.sync();
        return false;
    }
    private isThere(chatId: string): boolean {
        return this.adapter.getSnapshot().chats.some(chat => chat.id === chatId);
    }
    private blockedReasonForDispatch(chatId: string): boolean {
        const chat = this.adapter.getSnapshot().chats.find(item => item.id === chatId);
        return !chat || chat.archived || chat.channelId !== null || this.history(chatId).phase !== 'ready';
    }
    private async dispatch(item: OutboxItem): Promise<void> {
        const chatId = item.command.chatId;
        const generation = ++item.generation;
        this.active.add(chatId);
        item.phase = 'sending';
        item.detail = '';
        this.publish();
        const timer = setTimeout(() => {
            if (!this.disposed && item.phase === 'sending' && item.generation === generation) {
                item.phase = 'unconfirmed';
                item.detail = unknownDetail;
                this.active.delete(chatId);
                this.publish();
            }
        }, this.timeoutMs);
        this.watchdogs.set(item.id, timer);
        try {
            const outcome = this.port ? await this.port.send({ id: item.id, command: item.command, shares: item.shares ?? null }) : await this.legacySend(item.command);
            if (!this.disposed && item.generation === generation)
                this.settle(item, outcome);
        }
        catch {
            if (!this.disposed && item.generation === generation && !['accepted'].includes(item.phase)) {
                item.phase = 'unconfirmed';
                item.detail = unknownDetail;
            }
        }
        finally {
            clearTimeout(timer);
            this.watchdogs.delete(item.id);
            if (item.generation === generation)
                this.active.delete(chatId);
            if (!this.disposed) {
                this.publish();
                this.pump();
            }
        }
    }
    private async legacySend(command: ChatSendCommand): Promise<DeliveryOutcome> {
        const before = new Set(this.adapter.getSnapshot().messages.map(message => message.id));
        const result = await this.adapter.execute(command);
        if (!result.ok)
            return this.adapter.mode === 'scripted' ? { state: 'rejected', detail: result.message } : { state: 'unknown', detail: result.message || unknownDetail };
        // The frozen result has no required receipt ID. Only the local fixture fallback may identify its synchronous row.
        const local = this.adapter.mode === 'scripted' ? this.adapter.getSnapshot().messages.find(message => message.chatId === command.chatId && message.role === 'user' && !before.has(message.id)) : undefined;
        return { state: 'accepted', messageId: result.id ?? local?.id ?? null };
    }
    private settle(item: OutboxItem, outcome: DeliveryOutcome): void {
        if (item.phase === 'accepted')
            return; // A late failure must not overwrite an authoritative acceptance.
        if (outcome.state === 'accepted') {
            item.phase = 'accepted';
            item.acceptedAt = Date.now();
            item.messageId = outcome.messageId;
            item.detail = '';
        }
        else if (outcome.state === 'rejected' && outcome.isBack === true)
            this.sendBack(item, outcome.detail);
        else if (outcome.state === 'rejected') {
            item.phase = 'failed';
            item.detail = outcome.detail;
        }
        else {
            item.phase = 'unconfirmed';
            item.detail = outcome.detail || unknownDetail;
        }
        if (outcome.state !== 'unknown') {
            this.active.delete(item.command.chatId);
            clearTimeout(this.watchdogs.get(item.id));
        }
    }
    /** `item` was written while its chat was separate, and the chat shares now (`why`): it's back in its box, with what waits behind it and was written then too. */
    private sendBack(item: OutboxItem, why: string): void {
        const then = this.items.filter(other => other === item || (other.command.chatId === item.command.chatId && other.phase === 'queued' && other.shares === 'separate'));
        this.returned(this.takeOut(new Map(then.map(other => [other, why]))));
    }
    private observeHistory(): void {
        const histories = this.port?.getSnapshot().histories ?? {};
        for (const [chatId, timer] of this.historyDeadlines) {
            if (histories[chatId]?.phase !== 'loading') {
                clearTimeout(timer);
                this.historyDeadlines.delete(chatId);
            }
        }
        for (const [chatId, history] of Object.entries(histories)) {
            if (history.phase !== 'loading' || this.historyDeadlines.has(chatId))
                continue;
            this.historyDeadlines.set(chatId, setTimeout(() => {
                if (!this.disposed && this.port?.getSnapshot().histories[chatId]?.phase === 'loading') {
                    this.historyErrors.set(chatId, 'Loading is taking too long. Try again; your draft is kept.');
                    this.publish();
                }
            }, this.timeoutMs));
        }
    }
    private persist(): void {
        const outbox: SavedSend[] = [];
        for (const item of this.items)
            if (item.phase !== 'accepted')
                outbox.push({ id: item.id, batchId: item.batchId, command: item.command, phase: item.phase, detail: item.detail, ...(item.shares ? { shares: item.shares } : {}) });
        try {
            this.persisted = this.port?.saveRecovery?.({ version: 1, drafts: [...this.drafts.values()], outbox }) ?? false;
        }
        catch {
            this.persisted = false;
        }
    }
    /** Keep what's unsent, then tell `told`: what the owner did by default, or the stream's listener for what the port heard. */
    /** Tells `listener` each time the connection, a chat's history or what's waiting changes, until what this gives is called. */
    subscribe(listener: () => void): () => void {
        this.listeners.add(listener);
        return () => { this.listeners.delete(listener); };
    }
    private publish(told: () => void = this.changed): void {
        if (!this.disposed) {
            this.persist();
            told();
            for (const listener of this.listeners)
                listener();
        }
    }
    dispose(): void {
        this.disposed = true;
        this.unlisten?.();
        for (const timer of this.watchdogs.values())
            clearTimeout(timer);
        this.watchdogs.clear();
        for (const timer of this.historyDeadlines.values())
            clearTimeout(timer);
        this.historyDeadlines.clear();
    }
}
