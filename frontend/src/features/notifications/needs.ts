// What waits for the owner, from the places that keep it: approvals in the
// chat, scheduled work on hold, and proposals on the Memory page. The one source
// for the Notifications page and for the number on the way to it, so that both
// say what those places show. Each only leads there: nothing is decided from here.
import type { AppContext } from '../../app/context.js';
import type { IconName } from '../../protocol/models.js';
import { waitingIn } from '../../session/review.js';
import { attentionId } from '../context/schedules.js';
import { domainPending } from '../approvals/domain.js';
import { doubts, reviewInChat, waits } from '../approvals/surfaces.js';
import { TRAY_NOTE_ID, unsentMessages, waitingMessage, type WaitingMessage } from '../chat/file-in.js';
import { WAITING_TITLE, otherWaiting, waitingDetail } from '../chat/file-waits.js';
import { chatName, isSideChat } from '../chat/side-chats.js';
import { waitingId } from '../library/live-inbox.js';
import { reviewId } from '../memory/memory.js';
export interface Need {
    /** Its id on the page. */
    readonly id: string;
    readonly icon: IconName;
    /** What it is, and what's said of it: untrusted text when it's in the agent's words, a task's or a file's name. The page shows what's hidden in it. */
    readonly title: string;
    readonly detail: string;
    /** When it was asked, as RFC 3339; or as its place words it. Empty when that isn't known. */
    readonly asked: string;
    readonly when: string;
    /** Takes the owner to where they decide it. */
    open(): void;
}
/** Goes to `page`, and to the thing with the id `on` there, when it's there. */
export function lead(ctx: AppContext, page: 'schedule' | 'memory' | 'library' | 'feed' | 'ideas', on = ''): void {
    ctx.navigate(page);
    (document.getElementById(on) ?? document.getElementById('main'))?.focus();
}
/** Takes the owner to what's said of a message and its files, over the message box of its chat. Not on to an answer: the same key once more would press it. */
function openWaiting(ctx: AppContext, message: WaitingMessage): void {
    ctx.navigate('chat', message.chatId);
    if (innerWidth <= 1100) {
        ctx.ui.contextOpen = false;
        ctx.render();
    }
    (document.getElementById(TRAY_NOTE_ID) ?? document.getElementById('main'))?.focus();
}
/** Takes the owner to a file that waits for their yes, on the Library page. Not on to an answer. */
function openFile(ctx: AppContext, id: string): void {
    ctx.navigate('library', 'inbox');
    (document.getElementById(waitingId(id)) ?? document.getElementById('main'))?.focus();
}
/** All that waits, the work that stands still for it first. */
export function needsYou(ctx: AppContext): readonly Need[] {
    const waiting = waitingMessage(ctx);
    // A message that waits for the owner's word on its files, one of which holds a secret, or may; and one that never went.
    const messages = [...(waiting === null ? [] : [waiting]), ...unsentMessages(ctx)];
    return [
        ...ctx.approvals.pending().map((request): Need => ({ id: `need-${request.id}`, icon: 'shield', title: request.description, detail: `${doubts(request) ?? waits(request)}${isSideChat(ctx, request.chatId) ? ` In ${chatName(ctx, request.chatId)}.` : ''}`, asked: request.askedAt ?? '', when: '', open: () => reviewInChat(ctx, request) })),
        ...messages.map((message): Need => ({ id: `need-${message.id}`, icon: 'file', title: message.title, detail: message.detail, asked: '', when: '', open: () => openWaiting(ctx, message) })),
        ...otherWaiting(ctx).map((file): Need => ({ id: `need-${file.id}`, icon: 'file', title: WAITING_TITLE, detail: waitingDetail(ctx, file), asked: '', when: '', open: () => openFile(ctx, file.id) })),
        ...domainPending(ctx).map((item): Need => ({ id: `need-${item.id}`, icon: 'shield', title: item.title, detail: item.detail, asked: '', when: '', open: () => ctx.navigate('chat', item.chatId) })),
        ...ctx.state.browserTasks.flatMap((task): Need[] => task.codeRequest === undefined ? [] : [{ id: `need-${task.codeRequest.id}`, icon: 'key', title: 'A site asks for a one-time code', detail: task.codeRequest.origin, asked: '', when: '', open: () => ctx.openBrowser(task.id) }]),
        ...(ctx.attention?.items() ?? []).map((item): Need => ({ id: `need-${item.id}`, icon: 'clock', title: item.title, detail: item.detail, asked: '', when: item.when === '' ? '' : `Due ${item.when}`, open: () => lead(ctx, 'schedule', attentionId(item.id)) })),
        ...waitingIn(ctx.review?.current()).map((entry): Need => ({ id: `need-${entry.id}`, icon: 'memory', title: entry.kind, detail: entry.change, asked: '', when: entry.date, open: () => lead(ctx, 'memory', reviewId(entry.id)) })),
    ];
}
/** The lists of what waits that weren't read, in the page's words: with one of them, it can't be said that nothing does. */
export function needsNotRead(ctx: AppContext): {
    readonly coming: boolean;
    readonly missing: readonly string[];
} {
    const { attention, review } = ctx;
    const [scheduled, proposed] = [attention?.view() ?? 'read', review?.current().kind ?? 'read'];
    return {
        coming: scheduled === 'unread' || proposed === 'unread' || ctx.approvals.isComing,
        missing: [
            ...(scheduled === 'failed' ? attention?.missing?.() ?? ['your scheduled work'] : []),
            ...(proposed === 'failed' ? ['what waits on your Memory page'] : []),
        ],
    };
}
/** Reads again what waits for the owner, for the number on the way to the page. */
export function readWaiting(ctx: Pick<AppContext, 'attention' | 'review'>): void {
    ctx.attention?.opened();
    ctx.review?.opened();
}
/** The lists being read again from here: one still on its way isn't asked for twice. */
const reading = new Set<object>();
function once(list: object | undefined, read: () => Promise<void> | undefined): void {
    if (list === undefined || reading.has(list))
        return;
    reading.add(list);
    void read()?.finally(() => { reading.delete(list); });
}
/** Reads again what the broker changes without the app being told, for the page and the number. */
export function readNeeds(ctx: Pick<AppContext, 'attention' | 'review' | 'ideas' | 'feed' | 'agentFiles' | 'memoryDetails' | 'delivery'>): void {
    readWaiting(ctx);
    ctx.ideas?.opened();
    ctx.feed?.opened();
    if (ctx.delivery.connection.kind !== 'ready')
        return;
    once(ctx.agentFiles, () => ctx.agentFiles?.refresh());
    once(ctx.memoryDetails, () => ctx.memoryDetails?.retry());
}
