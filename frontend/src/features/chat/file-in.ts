// Giving the agent files from the chat (WO-041, #612): picking them, the card
// each has above the message box, what's said while they and the message go,
// and what the chat shows of the broker's word that one was put. The owner's
// name for a file is untrusted text: shown only inert, in an isolated
// direction, its hidden characters shown as code points, and never put in a
// message's own text.
import type { AppContext } from '../../app/context.js';
import type { DeepReadonly, Message } from '../../protocol/models.js';
import type { FileSend, GivenFile, InboxPort } from '../../session/inbox.js';
import type { StagedFile, TrayAsker, TrayHold, TrayStop } from './file-tray.js';
import { h, scrolledByKeyboard } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { button, iconButton } from '../../components/ui.js';
import { revealedText, revealedValue } from '../approvals/fields.js';
import { SECRET_SUFFIX, isInboxName, isStoppable, sizeWords } from '../../session/inbox.js';
import { glyph } from './file-out.js';
import { FileTray } from './file-tray.js';
import { apart, waitingAnswers, waitingCard, yesWords } from './file-waits.js';
import { extensionLabel } from './message-actions.js';
import { homeChat } from './side-chats.js';
import { withCommands } from '../../components/commands.js';
/** Whether the composer offers a file: the preview's own attach, or, live, giving one to the agent where a file is taken. */
export function offersFiles(ctx: AppContext): boolean {
    return ctx.state.mode !== 'live' || takesFiles(ctx, ctx.ui.chatId);
}
/** Whether the chat `chatId` may be given a file. */
export function takesFiles(ctx: AppContext, chatId: string): boolean {
    return ctx.state.mode === 'live' && ctx.inbox?.takes(chatId) === true;
}
/** The most files taken at a time, as the demo takes. */
export const AT_ONCE = 20;
/** `one` for one file, and `more` for more. */
function many(count: number, one: string, more: string): string {
    return count === 1 ? one : more;
}
/** The first of `files`, as many as are taken at a time; the owner is told of the rest. */
export function fewEnough(ctx: Pick<AppContext, 'toast'>, files: readonly File[]): readonly File[] {
    if (files.length > AT_ONCE)
        ctx.toast(`Choose up to ${AT_ONCE} files at a time. Only the first ${AT_ONCE} are here.`, true);
    return files.slice(0, AT_ONCE);
}
/** Puts `files` beside the message of the chat `chatId`, and the keyboard in its box, but not where that would bring up a phone's. */
export function addFiles(ctx: AppContext, chatId: string, files: readonly File[]): void {
    const tray = ctx.tray;
    if (tray === undefined || files.length === 0)
        return;
    const taken = fewEnough(ctx, files);
    if (!tray.add(chatId, taken)) {
        ctx.toast('Your message is on its way. Add more files once it has gone.', true);
        return;
    }
    const large = taken.filter(file => file.size > (ctx.inbox?.limit ?? 0)).length;
    if (large > 0)
        ctx.toast(many(large, 'A file is larger than Hatchling takes, so it won’t go with your message.', `${large} files are larger than Hatchling takes, so they won’t go with your message.`), true);
    ctx.render();
    if (window.innerWidth > 800)
        document.getElementById('message-input')?.focus({ preventScroll: true });
}
/** Picks files, any kind, for the message in the chat open now. */
export function pickFiles(ctx: AppContext): void {
    const chatId = ctx.ui.chatId;
    const input = h('input', { type: 'file', multiple: true, 'aria-label': 'Choose files to give Hatchling' });
    input.addEventListener('change', () => addFiles(ctx, chatId, [...(input.files ?? [])]));
    input.click();
}
/** The owner's name for a file, inert. */
function named(name: string): HTMLElement {
    return h('span', { class: 'given-file-name' }, revealedValue(name));
}
/** What a send says, under its name. */
function sendWords(send: FileSend): string {
    switch (send.state) {
        case 'waiting':
            return 'Waiting its turn';
        case 'sending':
            // Every part is in: the agent's computer may wait its turn at its disk.
            return send.sent === send.parts ? 'Waiting for the agent’s computer to take it…' : 'Giving it to Hatchling…';
        case 'refused':
            return `Not given. ${send.detail}`;
        case 'unknown':
            return send.detail;
    }
}
/** One file's card: its name, how it goes, and taking it away while that can be done. `place` tells it from others of its name. */
function trayCard(ctx: AppContext, tray: FileTray, port: InboxPort, file: StagedFile | FileSend, place: string): HTMLElement {
    const send = 'state' in file ? file : null;
    const isWorking = send?.state === 'waiting' || send?.state === 'sending';
    const isFailed = send !== null && !isWorking;
    const copy = h('span', { class: 'file-tray-copy' }, named(file.name), h('span', { class: 'file-tray-detail' }, ...(send === null ? [sizeWords(file.bytes)] : withCommands(`${sizeWords(file.bytes)} · ${sendWords(send)}`))));
    if (send?.state === 'sending')
        copy.append(h('progress', { max: Math.max(1, send.parts), value: send.sent, 'aria-label': `${revealedText(send.name)}, given so far` }));
    if (send?.state === 'unknown')
        copy.append(button('Check status', () => { void port.refresh().then(() => ctx.navigate('library', 'inbox')); }, { variant: 'link', id: `check-${send.id}` }));
    const card = h('li', { class: `file-tray-card${isFailed ? ' failed' : ''}`, 'data-file': file.id }, isFailed ? h('span', { class: 'file-tray-warning', 'aria-hidden': 'true' }, icon('warning', 20)) : glyph(file.name), copy);
    if (send === null || !isWorking || isStoppable(send)) {
        const remove = iconButton('close', `Take away ${revealedText(file.name)}${place}`, () => {
            tray.remove(file.id);
            ctx.render();
        });
        remove.id = `take-away-${file.id}`;
        // Not on to another file's, nor the message box: the same key once more would use it.
        remove.dataset['focusNext'] = 'composer-files composer main';
        card.append(remove);
    }
    return card;
}
/** Why a message in its box didn't go when the connection was lost, and what to do. */
const LOST = 'The connection was lost after a file went in, and if Hatchling restarted, it isn’t told of that file. It’s in the agent’s inbox, so name it in your message.';
const UNGIVEN = 'The agent wasn’t given the file, so your message hasn’t been sent. It’s still in its box.';
const UNCONFIRMED = 'It isn’t known whether the agent got the file, so your message hasn’t been sent.';
const LISTED = 'The Library, under Given to the agent, lists what it has.';
/** Why a message didn't go, in the owner's words. */
const STOPPED: Readonly<Record<TrayStop, string>> = {
    failed: 'Your message hasn’t been sent: a file wasn’t given.',
    lost: `Your message hasn’t been sent. ${LOST}`,
    changed: 'Your message changed while its files were going, so it hasn’t been sent.',
    removed: 'The file is out of the agent’s inbox. Your message hasn’t been sent.',
    dismissed: 'You took the file away, so your message hasn’t been sent. It’s still here.',
    asked: 'Your message hasn’t been sent, and is still here. Answer the question above the message box first.',
    ungiven: UNGIVEN,
    unconfirmed: `${UNCONFIRMED} ${LISTED}`,
    blocked: 'Your message can’t be sent right now. It’s still here.',
};
/** How long the broker's word that the agent is at work may be behind its word that it took a message. */
const COMING_MS = 5000;
/**
 * Whether a message sent already is about to set the agent to work: it's on
 * its way, or the broker took it a moment ago, and the chat doesn't show it
 * yet, or shows nothing said after it. No longer than a moment: what the
 * broker said since may never come, as when the connection was lost.
 */
function isComing(app: Pick<AppContext, 'state' | 'delivery'>, inbox: InboxPort, chatId: string): boolean {
    const said = app.state.messages.filter(message => message.chatId === chatId && ['text', 'notice', 'error', 'attachment'].includes(message.kind) && inbox.given(message.id) === undefined && inbox.held(message.id) === undefined && !message.id.endsWith(SECRET_SUFFIX));
    return app.delivery.entries(chatId).some(item => item.phase === 'sending' || (item.phase === 'accepted' && item.messageId !== null && Date.now() - (item.acceptedAt ?? 0) < COMING_MS && (said.at(-1)?.id === item.messageId || !said.some(message => message.id === item.messageId))));
}
/** Why something that starts the agent isn't done now, in the owner's words. */
const HELD: Readonly<Record<TrayHold, string>> = {
    secret: 'Not yet: a file that may hold a secret waits for your word. The question is in the chat, above the message box.',
    telling: 'Not yet: Hatchling is being told of the file you allowed. Try again in a moment.',
    files: 'Not yet: a file is still going to Hatchling. Try again once it’s in.',
    history: 'Not yet: the app is catching up with Hatchling. Try again in a moment.',
};
/** The same, in a chat that takes no files itself. */
const HELD_ELSEWHERE = 'Not yet: a file that may hold a secret waits for your word. The question is in the main chat.';
/** What's said of a file the owner allowed that the agent may not be told of: the broker didn't take their word, or hasn't said. */
const UNWORDED = {
    failed: 'Hatchling couldn’t be told of the file you allowed',
    late: 'Hatchling didn’t say whether it was told of the file you allowed',
} as const;
/** The same where the broker keeps nothing back by the file's id: it doesn't say why. */
const NOT_KEPT_BACK = 'The file you allowed had been allowed already or taken out, or Hatchling restarted since. If Hatchling doesn’t know of it, name it in a message.';
/** The tray of a live `app`: `saved` gives the words kept for a chat that isn't open, and `soon` has the page drawn. */
export function trayFor(app: Pick<AppContext, 'state' | 'ui' | 'delivery' | 'call' | 'completeQueuedDraft' | 'endOfChat' | 'toast' | 'sideChats'>, inbox: InboxPort, saved: (chatId: string) => string, soon: () => void): FileTray {
    let waking = false;
    const tray = new FileTray({
        inbox,
        draft: chatId => (chatId === app.ui.chatId ? app.ui.draft : saved(chatId)).trim(),
        chats: () => app.state.chats.map(chat => chat.id).filter(id => inbox.takes(id)),
        connected: () => app.delivery.connection.kind === 'ready',
        caughtUp: () => inbox.caughtUp(),
        calling: chatId => app.call?.takes(chatId) === true && app.call.current().kind === 'on',
        working: chatId => {
            // After a reconnect too: a message sent into a run that's on tells it of no file.
            if ((app.sideChats?.turn(chatId) ?? app.state.turn) !== 'idle' || inbox.mayWork())
                return true;
            const isSoon = isComing(app, inbox, chatId);
            // Nothing else may be heard once that moment is over.
            if (isSoon && !waking) {
                waking = true;
                setTimeout(() => {
                    waking = false;
                    tray.step();
                }, COMING_MS);
            }
            return isSoon;
        },
        untold: chatId => inbox.untold(chatId),
        taken: chatId => app.delivery.entries(chatId).filter(item => item.phase === 'accepted').length,
        // A message in a side chat waits for the same word, asked for in this one.
        queued: chatId => !app.delivery.restoredQueue && [chatId, ...app.state.chats.map(chat => chat.id).filter(id => !inbox.takes(id))].some(id => app.delivery.entries(id).some(item => item.phase === 'queued')),
        writtenFor: chatId => app.delivery.writtenFor(chatId),
        choosing: () => app.delivery.choosing(),
        deliver: ({ chatId, text, written, isForChoice }) => {
            if (!app.delivery.enqueue(chatId, text, [], undefined, { written, isForChoice }))
                return false;
            app.completeQueuedDraft(chatId, text, []);
            if (app.ui.chatId === chatId)
                app.endOfChat();
            return true;
        },
        resume: () => app.delivery.sync(),
        changed: soon,
        stepped: () => {
            // A call held back is over with what held it: the question's answered, or put off, or the file is in.
            const view = app.call?.current();
            if (view?.kind === 'over' && view.held === true && (tray.waits('main') === null || (tray.waits('main') === 'secret' && tray.stage('main') === null)))
                app.call?.dismiss();
        },
        asks: chatId => {
            if (app.ui.route === 'chat' && app.ui.chatId === chatId)
                return;
            if (tray.stage(chatId) === 'yes')
                app.toast(`${YES_TITLE}, in ${homeChat(app)}. The agent can’t reach the file until then.`, true);
            else
                app.toast(`${ASKED[tray.asker(chatId) ?? 'message'].title}, in ${homeChat(app)}: a file in the agent’s inbox may hold a secret.`, true);
        },
        worded: (word, isAsked) => app.toast(word === 'gone' ? NOT_KEPT_BACK : `${UNWORDED[word]}${isAsked ? `, so nothing has gone. The question is in ${homeChat(app)} again.` : '.'}`, true),
        stopped: (why, hasWords) => {
            // The owner took the file out themselves, and is told that already.
            if (why !== 'removed')
                app.toast(why === 'failed' && !hasWords ? 'A file wasn’t given. The chat says why.' : STOPPED[why], true);
        },
    });
    app.delivery.waits = chatId => tray.waits(chatId) !== null;
    app.delivery.boxEnded = isTaken => tray.choiceEnded(isTaken);
    inbox.guard((chatId, isSound) => {
        const why = tray.stops(chatId, isSound);
        return why === null ? '' : why === 'secret' && !inbox.takes(chatId) ? HELD_ELSEWHERE : HELD[why];
    });
    return tray;
}
/** Where the files and the message on their way are, but for the owner's word being waited for. */
function stageWords(tray: FileTray, chatId: string): string {
    const count = tray.count(chatId);
    const files = many(count, 'file', 'files');
    const hasWords = tray.withWords(chatId);
    switch (tray.stage(chatId)) {
        case 'connection':
            return `${tray.isConnected ? 'Catching up with Hatchling.' : 'Not connected.'} Your ${!hasWords ? many(count, 'file goes', 'files go') : tray.hasFiles(chatId) ? `${files} and message go` : 'message goes'} once ${tray.isConnected ? 'that’s done' : 'the connection is back'}.`;
        case 'files':
            return `Giving Hatchling your ${files}.${hasWords ? ' Your message goes after.' : ''}`;
        case 'telling':
            return `Letting Hatchling know of what you allowed.${hasWords ? ' Your message goes after.' : ''}`;
        case 'yes': {
            // Asked for till each is answered; then said once.
            const awaited = tray.awaiting(chatId);
            const isGiving = awaited.some(file => file.answering === true);
            return awaited.some(file => file.answering === null) ? '' : isGiving ? `Giving the agent your ${many(awaited.length, 'file', 'files')}. Your message goes after.` : awaited.length > 0 ? 'Deleting Hatchling’s copy of your file.' : `Hatchling hasn’t said yet what came of your answer for your ${many(tray.unsettled(chatId).length, 'file', 'files')}. Your message waits until it does.`;
        }
        case 'answer':
            return `Your ${files} ${many(count, 'is', 'are')} in. Your message waits until Hatchling has finished what it’s doing, so it’s told of ${many(count, 'the file', 'the files')} with it. Sent now, it isn’t told until the message after.`;
        default:
            return '';
    }
}
/** What a message that waits for the owner's yes to a file is called. */
const YES_TITLE = 'Your message waits for your yes to a file';
/** How the question is said, by what waits for the answer. */
const ASKED: Readonly<Record<TrayAsker, {
    readonly title: string;
    /** What waits, before what comes of it. */
    readonly waits: string;
    readonly go: string;
}>> = {
    message: { title: 'Your message waits for your word', waits: 'Your message hasn’t gone: once it does,', go: 'Send anyway' },
    outbox: { title: 'Your message waits for your word', waits: 'Your message hasn’t gone: once it does,', go: 'Send anyway' },
    call: { title: 'Your call waits for your word', waits: 'In your call it hears only silence till you say. Once it hears you again,', go: 'Go on anyway' },
    press: { title: 'Hatchling waits for your word', waits: 'Nothing was started. If you go on, press it again:', go: 'Go on anyway' },
};
/** What's asked of the owner after the names of the files: `secret` of them hold a secret, and of `unsure` nobody knows whether they're in. With `mayMiss` there may be others, and with none named, only those. */
function secretWords(asker: TrayAsker, secret: number, unsure: number, mayMiss: boolean): string {
    const count = secret + unsure;
    if (count === 0)
        return `Hatchling hasn’t said what’s in the agent’s inbox. A file you don’t see here may be in it, and hold a secret. ${ASKED[asker].waits} Hatchling may come across any that is, and read it.`;
    const why = unsure === 0
        ? `${many(count, 'holds a secret Hatchling keeps, or couldn’t be checked. It’s', 'each hold a secret Hatchling keeps, or couldn’t be checked. They’re')} in the agent’s inbox already, where Hatchling may come across ${many(count, 'it', 'them')}.`
        : secret === 0
            ? `may be in the agent’s inbox: Hatchling didn’t say, nor whether ${many(count, 'it holds', 'they hold')} a secret.`
            : 'each hold a secret Hatchling keeps, or couldn’t be checked, or may be in the agent’s inbox without Hatchling having said so.';
    return `${why} ${ASKED[asker].waits} Hatchling is told of ${many(count, 'the file', 'the files')}, and may read ${many(count, 'it', 'them')}.${mayMiss ? ' Others may be in it too: Hatchling hasn’t said.' : ''}`;
}
/** What waits for the owner's word on files that hold a secret, or may, a message most often, and the chat it's in. */
export interface WaitingMessage {
    readonly id: string;
    readonly chatId: string;
    readonly title: string;
    /** With the owner's names for the files: untrusted text. */
    readonly detail: string;
}
/** What waits for the owner's word, if something does: for the pages that say what needs them. */
export function waitingMessage(ctx: Pick<AppContext, 'tray' | 'inbox'>): WaitingMessage | null {
    const chatId = ctx.tray?.chatId ?? null;
    const awaited = chatId === null ? [] : ctx.tray?.awaiting(chatId).filter(file => file.answering === null) ?? [];
    if (chatId !== null && awaited.length > 0)
        return { id: `files-${chatId}`, chatId, title: YES_TITLE, detail: `${awaited.map(file => `${file.name}${ctx.inbox === undefined ? '' : apart(ctx.inbox, file)}`).join(', ')} ${yesWords(awaited)}` };
    const asker = chatId === null ? null : ctx.tray?.asker(chatId) ?? null;
    if (ctx.tray === undefined || chatId === null || asker === null)
        return null;
    const [secret, unsure] = [ctx.tray.secrets(chatId), ctx.tray.unsure(chatId)];
    return { id: `files-${chatId}`, chatId, title: ASKED[asker].title, detail: `${[...secret, ...unsure].map(file => file.name).join(', ')} ${secretWords(asker, secret.length, unsure.length, ctx.tray.mayMiss(chatId))}`.trim() };
}
/** The messages still in their boxes that the owner may think were sent: none that they held back, or changed, themselves. */
export function unsentMessages(ctx: Pick<AppContext, 'tray'>): readonly WaitingMessage[] {
    const tray = ctx.tray;
    return tray?.unsent().map(({ chatId, why }) => ({ id: `unsent-${chatId}`, chatId, title: 'Your message hasn’t been sent', detail: why === 'lost' ? LOST : why === 'ungiven' ? UNGIVEN : why === 'unconfirmed' ? `${UNCONFIRMED} ${LISTED}` : `A file wasn’t given. ${tray.hasFiles(chatId) ? SEND_AGAIN : 'Send your message to go on without it.'}` })) ?? [];
}
/** What's to be said, to who hears the page, of files on their way: nothing once they've gone, or while the owner's word is waited for. */
export function trayProgress(ctx: Pick<AppContext, 'tray'>): string {
    const chatId = ctx.tray?.chatId ?? null;
    return ctx.tray === undefined || chatId === null ? '' : stageWords(ctx.tray, chatId);
}
const SEND_AGAIN = 'Send tries again, or take a file away to go on without it.';
/** What's said of a file that wasn't given, with the message still in its box. */
function failedWords(ctx: AppContext, tray: FileTray): string {
    const chatId = ctx.ui.chatId;
    const hasWords = ctx.ui.draft.trim() !== '';
    if (tray.hasFiles(chatId))
        return `${hasWords ? 'Your message hasn’t been sent. ' : ''}${SEND_AGAIN}`;
    return hasWords ? 'Your message hasn’t been sent. Send it to go on without what’s marked here.' : '';
}
/** The id of what's said of them, for a page that leads to it. */
export const TRAY_NOTE_ID = 'file-tray-note';
/** What's said of the files and the message on their way, or why they didn't go, and what the owner may do. It's drawn anew each time: `waiting.ts` says it aloud, once. */
function trayNote(ctx: AppContext, tray: FileTray, port: InboxPort): HTMLElement | null {
    const chatId = ctx.ui.chatId;
    const presses: HTMLElement[] = [];
    const press = (label: string, id: string, act: () => void): void => {
        const node = button(label, () => {
            act();
            ctx.render();
        }, { variant: 'link', id });
        node.dataset['focusNext'] = 'composer main';
        presses.push(node);
    };
    let words: (string | HTMLElement)[] = [];
    let answers: HTMLElement | null = null;
    const stage = tray.stage(chatId);
    switch (stage) {
        case 'connection':
        case 'files':
        case 'telling':
            words = [stageWords(tray, chatId)];
            break;
        case 'secret': {
            const held = tray.secrets(chatId);
            const unsure = tray.unsure(chatId);
            const asker = tray.asker(chatId) ?? 'message';
            words = [...[...held, ...unsure].flatMap((file, at) => [at === 0 ? '' : ', ', named(file.name)]), ` ${secretWords(asker, held.length, unsure.length, tray.mayMiss(chatId))}`];
            for (const file of held)
                if (isInboxName(file.placedAs))
                    press(held.length + unsure.length === 1 ? 'Remove the file' : `Remove ${file.placedAs}`, `remove-secret-${file.placedAs}`, () => removeFile(ctx, port, file.placedAs));
            press(ASKED[asker].go, 'send-anyway', () => tray.anyway());
            if (asker === 'press')
                press('Not now', 'hold-message', () => tray.hold());
            break;
        }
        case 'yes': {
            const awaited = tray.awaiting(chatId).filter(file => file.answering === null);
            if (awaited.length === 0) {
                words = [stageWords(tray, chatId)];
                // An answer that's on its way is done in a moment; one that got none may take till the app is connected again.
                if (tray.awaiting(chatId).length === 0)
                    press('Send without it', 'send-without', () => tray.without());
                break;
            }
            words = [...awaited.flatMap((file, at) => [at === 0 ? '' : ', ', named(file.name), apart(port, file)]), ` ${yesWords(awaited)}`];
            press('Send without it', 'send-without', () => tray.without());
            press('Don’t send yet', 'hold-message', () => tray.hold());
            answers = waitingAnswers(ctx, port, awaited, 'chat', presses.splice(0));
            break;
        }
        case 'answer':
            words = [stageWords(tray, chatId)];
            press('Send now', 'send-now', () => tray.now());
            break;
        case null: {
            const stop = tray.stop(chatId);
            const why = stop === null ? '' : stop === 'failed' ? failedWords(ctx, tray) : STOPPED[stop];
            if (why === '')
                return null;
            words = [why];
        }
    }
    // One in the outbox is edited or removed there.
    if (tray.holdsBox(chatId) && answers === null)
        press('Don’t send yet', 'hold-message', () => tray.hold());
    return h('div', { class: `file-tray-note${stage === null || stage === 'secret' || answers !== null ? ' attention' : ''}`, id: TRAY_NOTE_ID, tabindex: -1 }, h('p', {}, ...words), answers, presses.length === 0 ? null : h('div', { class: 'file-tray-presses' }, ...presses));
}
/** The files beside the message in the chat open now, or on their way with it, and what's said of them. */
export function fileTray(ctx: AppContext): HTMLElement[] {
    const { tray, inbox: port } = ctx;
    if (tray === undefined || port === undefined)
        return [];
    const chatId = ctx.ui.chatId;
    const files = [...tray.sends(chatId), ...tray.staged(chatId)];
    const parts: HTMLElement[] = [];
    if (files.length > 0) {
        const list = h('ul', { class: 'file-tray', id: 'composer-files', tabindex: -1, 'data-scroll': 'composer-files', 'aria-label': 'Files with your message' }, ...files.map(file => {
            const same = files.filter(other => other.name === file.name);
            return trayCard(ctx, tray, port, file, same.length > 1 ? `, ${same.indexOf(file) + 1} of ${same.length}` : '');
        }));
        scrolledByKeyboard(list);
        parts.push(list);
    }
    const note = trayNote(ctx, tray, port);
    if (note !== null)
        parts.push(note);
    return parts;
}
/** What's said of files with no message: how the agent hears of them. */
export function wordlessNote(count: number): string {
    return `Say what you’d like done with ${many(count, 'it', 'them')}. Without a message, Hatchling is told of ${many(count, 'the file', 'the files')} with your next one.`;
}
/** The file a message of the chat showed as given, and whether it is the warning after it. */
function givenBy(port: InboxPort, message: DeepReadonly<Message>): readonly [
    GivenFile,
    boolean
] | undefined {
    if (message.kind === 'notice') {
        const file = port.given(message.id);
        return file === undefined ? undefined : [file, false];
    }
    if (message.kind === 'error' && message.id.endsWith(SECRET_SUFFIX)) {
        const file = port.given(message.id.slice(0, -SECRET_SUFFIX.length));
        return file === undefined ? undefined : [file, true];
    }
    return undefined;
}
/** Asks before taking the file `placedAs` out of the agent's inbox, then does. */
export function removeFile(ctx: AppContext, port: InboxPort, placedAs: string): void {
    ctx.dialogs.confirm(`Remove ${placedAs} from the agent’s inbox?`, 'Hatchling can’t read it after this. Anything it already read or copied from it stays where it is. This can’t be undone.', () => {
        void port.remove(placedAs).then(result => ctx.toast(result.message, !result.ok));
    }, { label: 'Remove file', danger: true });
}
/**
 * What the chat shows of the broker's word that a file was given: a card on
 * the owner's side, by their own name for it, inert, with its name in the
 * inbox, and taking it out again. It's where the broker put it, before the
 * message sent after it: which message it came with, the broker doesn't say.
 * One that waits for the owner's yes, or did and isn't in, has its own card.
 * Nothing for any other message, or with no inbox to ask.
 */
export function givenFileCard(ctx: AppContext, message: DeepReadonly<Message>): HTMLElement | null {
    const port = ctx.inbox;
    const given = port === undefined ? undefined : givenBy(port, message);
    const held = given === undefined ? port?.held(message.id) : undefined;
    if (port !== undefined && held !== undefined)
        return waitingCard(ctx, port, held, 'its-message', !ctx.tray?.awaiting(ctx.tray.chatId ?? '').some(file => file.id === held.id));
    if (port === undefined || given === undefined || given[1])
        return null;
    const [file] = given;
    const type = extensionLabel(file.name);
    const known = `${type === undefined ? '' : `${type} · `}${sizeWords(file.bytes)}`;
    const card = h('article', { class: 'given-card given-in', 'aria-label': `You gave Hatchling ${revealedText(file.name)}` }, h('div', { class: 'native-file-card attachment-card' }, h('div', { class: 'native-file-open' }, glyph(file.name), h('div', { class: 'row-copy' }, h('strong', {}, revealedValue(file.name)), h('span', { class: 'native-file-type' }, known)))));
    // A name the inbox never gives is no file to remove.
    if (file.removed)
        card.append(h('p', { class: 'given-file-detail' }, 'Removed from the agent’s inbox since.'));
    else if (isInboxName(file.placedAs))
        card.append(h('p', { class: 'given-file-detail' }, 'In the agent’s inbox as ', h('code', { class: 'given-file-inbox-name' }, file.placedAs), ' ', button('Remove', () => removeFile(ctx, port, file.placedAs), { variant: 'link' })));
    return card;
}
/** Taking a file out again, under the warning that it holds a secret. Nothing for any other message. */
export function givenFileDetail(ctx: AppContext, message: DeepReadonly<Message>): HTMLElement | null {
    const port = ctx.inbox;
    const given = port === undefined ? undefined : givenBy(port, message);
    if (port === undefined || given === undefined || !given[1])
        return null;
    const [file] = given;
    if (file.removed)
        return h('p', { class: 'given-file-detail' }, 'Removed from the agent’s inbox since.');
    return isInboxName(file.placedAs) ? h('p', { class: 'given-file-detail' }, button('Remove it now', () => removeFile(ctx, port, file.placedAs), { variant: 'link' })) : null;
}
