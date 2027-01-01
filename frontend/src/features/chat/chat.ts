import type { ContextUse } from '../../session/usage.js';
import { fitNote } from '../settings/usage.js';
import { contextRows, countedNote, exactWords, headline, shareOf } from './context.js';
import { loadingImage } from '../../components/loading-image.js';
import { domainApprovalNotice } from '../approvals/domain.js';
import { renderTaskApprovalQueue } from '../approvals/surfaces.js';
import { streamEvent } from './stream-event.js';
import { connectionBanner, historyNotice, historyPlaceholder, outboxNotice, outboxRow } from './reliability-ui.js';
import { setupNotice } from '../setup/setup.js';
import { connectorBanner } from './connector-chats.js';
import { renderChatHeader } from './chat-header.js';
import { avatarAccentFromImage } from '../context/avatar-color.js';
import { browserMessageCard } from '../browser/session.js';
import { messageActions, nativeAttachment } from './message-actions.js';
import { floatingAgent, offersAgent } from '../context/presence.js';
import { bindIconMotion } from '../../components/motion.js';
import { callButton } from './call.js';
import { askedElsewhere, chatTurn, isSideChat, missedRun, missedWords, onlyInMain, runIn, unknownChat, waitingWords, waitsFor } from './side-chats.js';
import { addFiles, fewEnough, fileTray, givenFileCard, offersFiles, pickFiles, wordlessNote } from './file-in.js';
import { takeDrops } from './file-drop.js';
import { sayTooLong, tooLong } from './too-long.js';
import { givenElsewhere, givenInReply } from './file-out.js';
import { messageWords } from './code-block.js';
import type { AppContext } from '../../app/context.js';
import type { Part } from '../../app/chat-part.js';
import type { ArtifactFormat, DeepReadonly, Message } from '../../protocol/models.js';
import { h, scrolledByKeyboard } from '../../components/dom.js';
import { afterQuiet, elapsedSince } from '../../components/elapsed.js';
import { workingMark } from '../../components/working-mark.js';
import { icon } from '../../components/icons.js';
import { setFloatingMenuOpen } from '../../components/floating.js';
import { button, emptyState, iconButton, menu, pill } from '../../components/ui.js';
import { modelChip } from './model-chip.js';
import { whySentBack } from './model-wait.js';
import { purchaseCard } from './purchase-card.js';
export function renderChat(ctx: AppContext): HTMLElement {
    const chat = ctx.state.chats.find((item) => item.id === ctx.ui.chatId);
    if (!chat && ctx.sideChats?.mayHave(ctx.ui.chatId)) {
        const connection = connectionBanner(ctx);
        // What it's called isn't known, nor whether there's anything to start anew in it.
        const unknown = { id: ctx.ui.chatId, title: 'Side chat', channelId: null, pinned: false, archived: true, unread: false };
        return h('section', { class: `chat-view${connection ? ' has-chat-notice' : ''}`, 'data-scroll': `view-${ctx.ui.chatId}` }, renderChatHeader(ctx, unknown), h('div', { class: 'chat-notices' }, connection), unknownChat(ctx));
    }
    if (!chat)
        return h('section', { class: 'chat-view' }, renderChatHeader(ctx, undefined), emptyState('chat', 'This conversation is not available.', 'Open Chats to choose an available conversation.'));
    const history = ctx.delivery.history(chat.id);
    const messages = messagesOf(ctx, chat.id);
    const part = ctx.chatParts.of(chat.id, messages);
    const rows = [...messageRows(ctx, messages, part), ...below(ctx, chat.id, part)];
    const column = h('div', { class: 'chat-column' }, messages.length ? null : historyPlaceholder(ctx), ...above(ctx, chat.id, part), ...rows);
    const stream = h('div', { class: `chat-scroll${messages.length === 0 ? ' has-history-state' : ''}`, 'data-scroll': `chat-${ctx.ui.chatId}`, role: 'log', 'aria-label': 'Conversation', 'aria-live': 'polite', 'aria-busy': history.phase === 'loading' }, column);
    scrolledByKeyboard(stream);
    // The browser knows only the ends of what's drawn. A key for something else than the chat is left alone: a field, or a box in it that scrolls by itself.
    stream.addEventListener('keydown', event => {
        const way = event.key === 'Home' ? 'earlier' : event.key === 'End' ? 'later' : null;
        const isOther = event.target instanceof Element && (event.target.closest('input, textarea, select, [contenteditable]') !== null || event.target.closest('[data-scroll]') !== stream);
        if (way === null || isOther || event.defaultPrevented || event.ctrlKey || event.altKey || event.metaKey || event.shiftKey || !column.querySelector(`:scope > .chat-more > #chat-${way}`))
            return;
        event.preventDefault();
        ctx.showEnd(way);
    });
    const connection = connectionBanner(ctx);
    const stale = historyNotice(ctx);
    const channel = chat.channelId ? connectorBanner(ctx, chat) : null;
    const setup = setupNotice(ctx);
    const header = renderChatHeader(ctx, chat);
    const call = callButton(ctx, 'top');
    if (call)
        header.append(call);
    const view = h('section', { class: `chat-view${connection || stale || channel || setup ? ' has-chat-notice' : ''}`, 'data-scroll': `view-${chat.id}` }, header, h('div', { class: 'chat-notices' }, connection, stale, channel, setup), stream, renderComposer(ctx, chat.channelId !== null));
    if (chat.channelId === null && offersFiles(ctx)) {
        const isLive = ctx.state.mode === 'live';
        takeDrops(view, isLive ? 'Drop files here to give them to Hatchling' : 'Drop files here to attach them', files => isLive ? addFiles(ctx, chat.id, files) : importFiles(ctx, chat.id, files), () => ctx.toast('A folder can’t be added. Choose the files in it, or put it in an archive first.', true));
    }
    else if (isSideChat(ctx, chat.id))
        takeDrops(view, 'Files go in the main chat', null, () => onlyInMain(ctx, 'files'));
    // On a call the picture is the call's own.
    if (offersAgent(ctx) && ctx.call?.current().kind !== 'on')
        view.append(floatingAgent(ctx));
    if (part.later === 0)
        nameLast(rows);
    const jump = iconButton('arrow', 'See more: jump to latest', () => { stream.scrollTo({ top: stream.scrollHeight, behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'instant' : 'smooth' }); }, 'jump-to-latest');
    jump.replaceChildren(h('span', {}, 'See more'), icon('chevron', 13));
    jump.removeAttribute('data-tooltip');
    jump.id = 'jump-to-latest';
    jump.dataset['focusNext'] = 'last-message main';
    // As it was, until the chat's place is known: the keyboard can be on it.
    jump.hidden = document.querySelector<HTMLElement>('#jump-to-latest')?.hidden ?? true;
    // Anchor to the actual composer, including multiline drafts and attachment chips.
    view.querySelector('.composer-area')?.append(jump);
    return view;
}
/** Where the keyboard goes on from once the chat's own end is in sight: what's there to read, and never a message about to be sent. */
function nameLast(rows: readonly HTMLElement[]): void {
    const last = rows.at(-1);
    // Not by an id: it has its own, or what's in it is known by the message's.
    last?.setAttribute('data-focus-name', 'last-message');
    last?.setAttribute('data-focus-next', 'last-message main');
    last?.setAttribute('tabindex', '-1');
}
/** The chat's messages, all of them: none while its history isn't known. */
function messagesOf(ctx: AppContext, chatId: string): readonly DeepReadonly<Message>[] {
    const history = ctx.delivery.history(chatId);
    return history.hasCache || history.phase === 'ready' ? ctx.state.messages.filter(message => message.chatId === chatId) : [];
}
type Drawn = Part<DeepReadonly<Message>>;
/** The rows of a part of `messages`, which are all the chat's. */
function messageRows(ctx: AppContext, messages: readonly DeepReadonly<Message>[], { earlier, drawn }: Drawn): HTMLElement[] {
    const lastAnswer = messages.findLastIndex(message => message.role === 'agent');
    return drawn.map((message, at) => renderMessage(ctx, message, { next: messages[earlier + at + 1], isAnswered: lastAnswer > earlier + at }));
}
/** What's above a part's rows: the way to earlier messages, or, at the chat's own top, what it gave in replies it doesn't show, kept apart under none. */
function above(ctx: AppContext, chatId: string, { earlier, drawn }: Drawn): HTMLElement[] {
    if (earlier > 0)
        return [moreMessages(ctx, 'earlier')];
    const elsewhere = chatId === 'main' && drawn.length > 0 ? givenElsewhere(ctx) : null;
    return elsewhere ? [elsewhere] : [];
}
/** What's below a part's rows: the way to later messages, or, at the chat's own end, what waits to be sent. */
function below(ctx: AppContext, chatId: string, { later }: Drawn): HTMLElement[] {
    return later > 0 ? [moreMessages(ctx, 'later')] : ctx.delivery.visibleEntries(chatId).map(item => outboxRow(ctx, item));
}
/** Adds the next messages to the chat drawn in `column`, and touches nothing that's there. Returns their rows. */
export function growChat(ctx: AppContext, column: HTMLElement, way: 'earlier' | 'later'): HTMLElement[] {
    const { chatId } = ctx.ui;
    const more = column.querySelector(`:scope > .chat-more > #chat-${way}`)?.parentElement;
    const messages = messagesOf(ctx, chatId);
    const part = more ? ctx.chatParts.more(chatId, messages, way) : null;
    if (!more || !part)
        return [];
    const rows = messageRows(ctx, messages, part);
    if (way === 'earlier') {
        more.after(...rows);
        if (part.earlier === 0)
            more.replaceWith(...above(ctx, chatId, part));
    }
    else {
        more.before(...rows);
        if (part.later === 0) {
            const waiting = below(ctx, chatId, part);
            more.replaceWith(...waiting);
            nameLast([...rows, ...waiting]);
        }
    }
    return rows;
}
/** The way to messages further up or down for who doesn't scroll: they're drawn as the owner nears them. */
function moreMessages(ctx: AppContext, way: 'earlier' | 'later'): HTMLElement {
    return h('div', { class: 'chat-more' }, button(`Show ${way} messages`, () => ctx.showMore(way), { id: `chat-${way}`, variant: 'ghost' }));
}
/** What a message's row says of what came after it: the next message, and whether the agent has said anything since. */
interface After {
    readonly next: DeepReadonly<Message> | undefined;
    readonly isAnswered: boolean;
}
function renderMessage(ctx: AppContext, message: DeepReadonly<Message>, after: After): HTMLElement {
    const given = message.kind === 'notice' ? givenFileCard(ctx, message) : null;
    // The owner gave it: it's on their side, as a message of theirs is.
    const user = message.role === 'user' || given !== null;
    // The one the owner was brought to keeps its mark, and the keyboard, as it's drawn again.
    const isShown = ctx.ui.shownMessage === message.id;
    const root = h('div', { class: `message-row ${user ? 'user' : 'agent'} kind-${message.kind}${isShown ? ' is-result' : ''}`, 'data-message-id': message.id, tabindex: isShown || ctx.ui.keyboardMessage === message.id ? -1 : null });
    if (message.source)
        root.append(pill(message.source, 'source-pill'));
    if (user && after.next?.kind === 'browser')
        root.append(h('time', { class: 'browser-message-time' }, message.time));
    if (given !== null)
        root.append(given);
    else if (message.kind === 'browser') {
        const task = ctx.state.browserTasks.find(item => item.id === message.taskId);
        if (task)
            root.append(browserMessageCard(ctx, task));
    }
    else if (message.kind === 'text') {
        root.append(h('div', { class: `bubble ${user ? 'user-bubble' : 'agent-bubble'}` }, messageWords(ctx, message)));
        // What the agent gave in this reply, from the Library (WO-043).
        const given = givenInReply(ctx, message);
        if (given !== null)
            root.append(given);
    }
    else if (message.kind === 'choice') {
        root.append(h('div', { class: 'bubble agent-bubble choice-bubble' }, h('p', {}, message.text), h('div', { class: 'choice-options', role: 'group', 'aria-label': message.text }, ...message.options.map((option) => {
            const choice = button(option, () => { void ctx.run({ type: 'message.choose', id: message.id, option }); }, { variant: 'ghost', className: `choice-button ${message.selected === option ? 'selected' : ''}`, disabled: message.selected !== null });
            choice.setAttribute('aria-label', option);
            choice.dataset['focusNext'] = 'message-input main';
            choice.setAttribute('aria-pressed', String(message.selected === option));
            return choice;
        }))));
    }
    else if (message.kind === 'purchase') {
        const purchase = ctx.state.purchases.find((item) => item.id === message.purchaseId);
        if (purchase)
            root.append(purchaseCard(ctx, purchase));
    }
    else if (message.kind === 'attachment') {
        const artifact = ctx.state.artifacts.find((item) => item.id === message.artifactId);
        root.append(h('p', { class: 'attachment-intro' }, message.text));
        if (artifact) {
            if (artifact.format === 'image' && artifact.asset) {
                const open = h('button', { class: 'message-image', 'aria-label': `Open ${artifact.title}`, type: 'button' }, loadingImage({ src: artifact.asset, alt: artifact.title, lazy: true }));
                open.addEventListener('click', () => ctx.openArtifact(artifact.id));
                root.append(open);
            }
            else {
                root.append(nativeAttachment(ctx, artifact));
            }
        }
        else {
            root.append(h('div', { class: 'missing-attachment', role: 'note' }, icon('file', 18), h('span', {}, 'This file is no longer available. The rest of your conversation is kept.')));
        }
    }
    else if (message.kind === 'secure') {
        root.append(h('article', { class: 'secure-card' }, h('div', { class: 'secure-icon' }, icon('lock', 22)), h('strong', {}, `Secure entry · ${message.service}`), h('p', { class: 'muted' }, 'Credentials go straight to secure storage, unreadable by the agent.'), message.completed ? pill('Handoff complete', 'good') : button('Open secure entry', () => openSecure(ctx, message.id, message.service), { icon: 'lock', variant: 'primary' }), h('span', { class: 'tiny muted' }, 'Demo: no credential values are collected.')));
    }
    else if (message.kind === 'code-request') {
        root.append(h('article', { class: 'secure-card' }, icon('keyboard', 22), h('p', {}, message.text), button(message.completed ? 'Site step completed' : 'Open secure browser step', () => {
            const body = h('div', { class: 'stack' }, h('p', {}, 'A real one-time code belongs on the site that requested it, never in chat or memory.'), h('div', { class: 'notice' }, icon('lock', 20), 'This local preview does not collect a code.'));
            const ref = ctx.dialogs.open('One-time site verification', body);
            body.append(button('Complete sample site step', () => { void ctx.run({ type: 'message.code-complete', id: message.id }); ref.close(); }, { variant: 'primary' }));
        }, { variant: 'secondary', disabled: message.completed })));
    }
    else if (message.kind === 'scheduled') {
        const evidenceId = message.evidenceId;
        // Scheduled messages expose evidence, not a job id. Keep the existing evidence action.
        root.append(h('article', { class: 'stream-event scheduled scheduled-message-card' }, h('header', {}, h('span', { class: 'schedule-symbol calendar', 'aria-hidden': 'true' }, icon('calendar', 32), h('span', { class: 'schedule-badge' }, icon('clock', 12))), h('div', {}, h('strong', {}, 'Scheduled update'), h('span', { class: 'eyebrow' }, 'Scheduled delivery'))), h('p', {}, message.text), evidenceId ? button('View evidence', () => ctx.openThread(evidenceId), { className: 'scheduled-evidence-button' }) : null));
    }
    else
        root.append(streamEvent(ctx, message));
    if (message.reaction) {
        const reaction = button(message.reaction, () => { void ctx.run({ type: 'message.react', id: message.id, reaction: '' }, true); }, { className: 'reaction-chip' });
        reaction.setAttribute('aria-label', `Remove ${message.reaction} reaction`);
        root.append(reaction);
    }
    // Until the agent answers: the answer says it arrived.
    if (user && ctx.delivery.receipt(message.id) && !after.isAnswered)
        root.append(h('div', { class: 'delivery-status delivery-confirmed', role: 'group', 'aria-label': 'Message sent' }, icon('check', 13), h('span', {}, 'Sent')));
    root.append(messageActions(ctx, message));
    return root;
}
function openSecure(ctx: AppContext, messageId: string, service: string): void {
    const body = h('div', { class: 'stack' }, h('div', { class: 'secure-handshake' }, icon('lock', 36), h('h3', {}, 'Private by design'), h('p', {}, `The live provider’s secure surface would open for ${service}. The agent receives only a protected reference.`)), h('p', { class: 'muted' }, 'This is a local handoff preview, not a credential vault. Do not enter passwords or security codes into the demo.'));
    const ref = ctx.dialogs.open('Secure entry', body);
    body.append(button('Complete sample handoff', () => { void ctx.run({ type: 'message.secure-complete', id: messageId }); ref.close(); }, { variant: 'primary', icon: 'shield' }));
}
/** Makes the message box as high as its words. What's around it keeps its height meanwhile, or the chat above would move. */
function fit(input: HTMLTextAreaElement): void {
    const area = input.closest<HTMLElement>('.composer-area');
    if (area)
        area.style.height = `${area.offsetHeight}px`;
    input.style.height = 'auto';
    input.style.height = `${Math.min(input.scrollHeight, 150)}px`;
    if (area)
        area.style.height = '';
}
/** As high as its draft, once it's on the page and can be measured. */
export function fitComposer(root: HTMLElement): void {
    const input = root.querySelector<HTMLTextAreaElement>('#message-input');
    if (input?.value) {
        fit(input);
        showCaret(input);
    }
}
/** Scrolls the message box to its end when the caret is there: what's written next is in sight. */
function showCaret(input: HTMLTextAreaElement): void {
    if (document.activeElement === input && input.selectionEnd === input.value.length)
        input.scrollTop = input.scrollHeight;
}
/** Puts the keyboard at the end of the message box, and the end in sight. */
export function writeOn(input: HTMLTextAreaElement): void {
    input.focus();
    input.setSelectionRange(input.value.length, input.value.length);
    showCaret(input);
}
function renderComposer(ctx: AppContext, readOnly: boolean): HTMLElement {
    if (readOnly)
        return h('div', { class: 'composer-area' }, renderTaskApprovalQueue(ctx) ?? domainApprovalNotice(ctx), h('div', { class: 'read-only-composer' }, icon('lock', 18), h('span', {}, 'Continue this conversation in its messaging app.')), h('p', { class: 'composer-caption' }, 'Messages, service updates and purchase reviews stay in this connector chat.'));
    const form = h('form', { class: 'composer', 'aria-label': 'Message composer' });
    const input = h('textarea', { id: 'message-input', rows: 1, placeholder: 'Message', 'aria-label': 'Message', autocomplete: 'off' });
    input.value = ctx.ui.draft;
    input.addEventListener('input', () => {
        ctx.ui.draft = input.value;
        fit(input);
        ctx.saveComposer();
        updateComposer();
    });
    /** Whether there are files to give with the message, and where they are once it's sent. */
    const hasGiven = (): boolean => ctx.tray?.hasFiles(ctx.ui.chatId) === true;
    const isGoing = ctx.tray?.holdsBox(ctx.ui.chatId) === true;
    input.readOnly = isGoing;
    const send = async (): Promise<void> => {
        const chatId = ctx.ui.chatId;
        const text = ctx.ui.draft.trim();
        const attachments = [...ctx.ui.attachmentNames];
        if ((!text && attachments.length === 0 && !hasGiven()) || ctx.delivery.blockedReason(chatId) || ctx.ui.preparingChats.has(chatId) || [...ctx.ui.fileImports.values()].some(item => item.chatId === chatId && item.phase === 'reading'))
            return;
        const long = tooLong(ctx, text);
        if (long !== null) {
            ctx.toast(long, true);
            return;
        }
        // Files to give go first, and the message once they're in: it stays here till then.
        if (ctx.tray?.send(chatId, text)) {
            ctx.render();
            document.getElementById('message-input')?.focus({ preventScroll: true });
            return;
        }
        ctx.ui.preparingChats.add(chatId);
        updateComposer();
        let avatarAccent: string | undefined;
        try {
            // The preview's alone. Live, nothing's waited for here: what a message goes with is settled as it's sent.
            if (ctx.state.mode === 'scripted' && /^change (?:my|your) avatar to/i.test(text)) {
                const asset = ctx.state.artifacts.find(item => attachments.includes(item.id) && item.format === 'image');
                if (asset?.asset)
                    avatarAccent = await avatarAccentFromImage(asset.asset);
            }
            // Queue immediately; clearing the original draft never waits on a transport receipt.
            if (!ctx.delivery.enqueue(chatId, text, attachments, avatarAccent)) {
                ctx.toast(ctx.delivery.blockedReason(chatId) || 'There is not enough room in the outbox. Your draft is kept.', true);
                return;
            }
            ctx.completeQueuedDraft(chatId, text, attachments);
            if (ctx.ui.chatId === chatId)
                ctx.endOfChat();
            ctx.render();
            if (ctx.ui.chatId === chatId) {
                document.getElementById('message-input')?.focus({ preventScroll: true });
                const currentScroll = document.querySelector('.chat-scroll');
                if (currentScroll)
                    currentScroll.scrollTop = currentScroll.scrollHeight;
            }
        }
        catch {
            ctx.toast('The message could not be prepared. Your draft is kept.', true);
        }
        finally {
            ctx.ui.preparingChats.delete(chatId);
            ctx.render();
        }
    };
    form.addEventListener('submit', (event) => { event.preventDefault(); void send(); });
    input.addEventListener('keydown', (event) => {
        if (event.key === 'Enter' && !event.shiftKey && !event.isComposing) {
            event.preventDefault();
            void send();
        }
    });
    // Live, a file goes to the agent's own computer, in the main chat alone: another chat says so.
    const isSide = isSideChat(ctx, ctx.ui.chatId);
    const attach = ctx.state.mode === 'live' ? iconButton('plus', 'Give Hatchling files', () => isSide ? onlyInMain(ctx, 'files') : pickFiles(ctx), 'give-file-button') : menu('Add attachments or voice', [
        { label: 'Add a photo', icon: 'image', action: () => chooseFile(ctx, true) },
        { label: 'Attach a file', icon: 'paperclip', action: () => chooseFile(ctx, false) },
        { label: 'Voice note preview', icon: 'audio', action: () => openVoice(ctx, 'note') },
        { label: 'Live voice call preview', icon: 'phone', action: () => openVoice(ctx, 'call') },
    ]);
    const summary = attach.querySelector('summary');
    summary?.replaceChildren(icon('plus', 22));
    // Enter, as the key it stands for (#777).
    const sendButton = h('button', { class: 'send-button glyph-only', type: 'submit', 'aria-label': 'Send message' }, enterGlyph());
    bindIconMotion(sendButton);
    const microphone = iconButton('mic', 'Voice dictation preview', () => openVoice(ctx, 'dictation'));
    // While the agent works, the send button's place, left of the
    // microphone, holds Stop (#777), until the owner types: then it's Send.
    const turn = chatTurn(ctx, ctx.ui.chatId);
    // A message that waits for another chat's run has none of its own to stop.
    const waited = turn === 'idle' ? null : waitsFor(ctx, ctx.ui.chatId);
    const missed = missedRun(ctx, ctx.ui.chatId);
    // Back again, one that was at work may be still: it can be stopped.
    const working = missed === null ? waited === null && turnAction(ctx.state.mode, turn) === 'stop' : missed.at === 'back' && missed.waitedFor === null;
    const stopButton = h('button', { class: 'stop-button glyph-only', id: 'stop-turn', 'data-focus-next': 'message-input main', type: 'button', 'aria-label': 'Stop', title: 'Stop the agent' }, stopGlyph());
    stopButton.addEventListener('click', () => {
        // The Command names no chat: it's the main one's.
        if (isSide)
            void ctx.sideChats?.stop(ctx.ui.chatId).then(result => ctx.toast(result.message, !result.ok));
        else
            void ctx.run({ type: 'turn.interrupt' });
    });
    const wordless = h('p', { class: 'file-tray-note', id: 'file-tray-wordless' }, wordlessNote(ctx.tray?.count(ctx.ui.chatId) ?? 1));
    // The box is described by it always: while the message fits, it has no words.
    const longWords = h('span', {});
    const longNote = h('div', { class: 'composer-hint', id: 'message-too-long' }, icon('warning', 14), longWords);
    const updateComposer = (): void => {
        const long = tooLong(ctx, input.value);
        longNote.hidden = long === null;
        longWords.textContent = long ?? '';
        sayTooLong(ctx, long);
        const hasContent = input.value.trim().length > 0 || ctx.ui.attachmentNames.length > 0 || hasGiven();
        // A message waiting for the agent to finish is beside Stop, which has it go.
        sendButton.hidden = !hasContent || (working && isGoing);
        stopButton.hidden = !working || (hasContent && !isGoing);
        wordless.hidden = isGoing || input.value.trim().length > 0 || (ctx.tray?.staged(ctx.ui.chatId).length ?? 0) === 0;
        sendButton.disabled = !hasContent || long !== null || isGoing || !!ctx.delivery.blockedReason(ctx.ui.chatId) || ctx.ui.preparingChats.has(ctx.ui.chatId) || [...ctx.ui.fileImports.values()].some(item => item.chatId === ctx.ui.chatId && item.phase === 'reading');
        sendButton.title = ctx.delivery.blockedReason(ctx.ui.chatId) || (long !== null ? 'Too long to send' : ctx.delivery.connection.kind !== 'ready' ? 'Queue message until the connection returns' : 'Send message');
        microphone.hidden = false;
    };
    // A real install takes a file in the chats that take one, and a call in the main chat.
    const call = callButton(ctx, 'composer');
    if (isGoing && attach instanceof HTMLButtonElement)
        attach.disabled = true;
    form.append(...(isSide || offersFiles(ctx) ? [attach] : []), input, sendButton, stopButton, ...(ctx.state.mode === 'live' ? call === null ? [] : [call] : [microphone]));
    updateComposer();
    const area = h('div', { class: 'composer-area' });
    const notice = outboxNotice(ctx);
    if (notice)
        area.append(notice);
    const blocked = ctx.delivery.blockedReason(ctx.ui.chatId);
    if (blocked) {
        const archived = ctx.state.chats.find(chat => chat.id === ctx.ui.chatId)?.archived;
        area.append(h('div', { class: 'composer-hint', id: 'composer-hint', role: 'status' }, icon(archived ? 'folder' : 'lock', 14), h('span', {}, blocked), archived ? button('Restore chat', () => { void ctx.run({ type: 'chat.archive', id: ctx.ui.chatId }, true); }, { variant: 'link', id: 'restore-current-chat' }) : null));
        input.setAttribute('aria-describedby', 'composer-hint');
    }
    for (const item of ctx.ui.fileImports.values()) {
        if (item.chatId !== ctx.ui.chatId)
            continue;
        const failed = item.phase === 'failed';
        area.append(h('div', { class: `file-import-status ${failed ? 'failed' : ''}`, role: 'status' }, h('span', { class: failed ? 'status-glyph' : 'status-glyph is-spinning' }, icon(failed ? 'warning' : 'refresh', 14)), h('span', {}, failed ? `${item.file.name}: ${item.error}` : `Preparing ${item.file.name}…`), failed ? button('Retry file', () => { void importLocalFile(ctx, item.id); }, { variant: 'link', id: `retry-import-${item.id}` }) : null, iconButton('close', `Remove ${item.file.name}`, () => { ctx.ui.fileImports.delete(item.id); ctx.render(); })));
    }
    if (missed !== null)
        area.append(h('div', { class: 'turn-state', id: 'turn-unseen', role: 'status' }, icon('pause', 14), missedWords(ctx, ctx.ui.chatId, missed)));
    else if (waited !== null)
        area.append(waitingWords(ctx, waited));
    else if (turn === 'working' && ctx.usage?.isAsking(ctx.ui.chatId) === true)
        area.append(h('div', { class: 'turn-state', id: 'waits-for-owner', role: 'status' }, icon('shield', 14), 'Waiting for your answer'));
    else if (turn !== 'idle') {
        // Live, the broker says what the run is doing: the chat says that, and how long it has been.
        const running = ctx.state.mode === 'live' && turn === 'working' ? runIn(ctx.state.threads, ctx.ui.chatId) : undefined;
        const stateLabel = turn === 'working' ? running?.statusTitle ?? 'Working on it' : turn === 'awaiting' ? 'Waiting for your confirmation' : turn === 'interrupted' ? 'Interrupted — context saved' : 'Stalled — waiting on a source';
        area.append(h('div', { class: 'turn-state', role: 'status' }, turn === 'working' ? workingMark() : icon('pause', 14), turn === 'working' ? h('span', { class: 'working-label' }, stateLabel) : stateLabel, running?.startedAt ? elapsedSince(running.startedAt, ctx.usage?.askedFor(ctx.ui.chatId)) : null, writtenWords(ctx), turnButton(ctx)));
        const waiting = turn === 'working' ? ctx.usage?.waitingSince(ctx.ui.chatId) ?? null : null;
        if (waiting !== null)
            area.append(afterQuiet(waiting, QUIET_WORDS));
    }
    const elsewhere = askedElsewhere(ctx);
    if (elsewhere)
        area.append(elsewhere);
    if (ctx.ui.attachmentNames.length)
        area.append(h('div', { class: 'attached-files' }, ...ctx.ui.attachmentNames.map((id) => h('span', { class: 'attachment-chip' }, icon('file', 14), ctx.state.artifacts.find((item) => item.id === id)?.title ?? 'Local file', iconButton('close', 'Remove attachment', () => { ctx.ui.attachmentNames = ctx.ui.attachmentNames.filter((item) => item !== id); ctx.render(); })))));
    const approval = renderTaskApprovalQueue(ctx) ?? domainApprovalNotice(ctx);
    if (approval)
        area.append(approval);
    const files = fileTray(ctx);
    if (ctx.tray !== undefined) {
        // Somewhere for the keyboard to go on from, that no key uses.
        form.id = 'composer';
        form.tabIndex = -1;
    }
    if (files.length > 0) {
        area.append(...files, wordless);
        const said = files.find(part => part.id === 'file-tray-note') ?? (wordless.hidden ? undefined : wordless);
        if (said !== undefined)
            input.setAttribute('aria-describedby', said.id);
    }
    const back = whySentBack(ctx);
    if (back !== null) {
        area.append(h('div', { class: 'composer-hint', id: 'sent-back', role: 'status' }, icon('warning', 14), h('span', {}, back)));
        input.setAttribute('aria-describedby', [input.getAttribute('aria-describedby'), 'sent-back'].filter(Boolean).join(' '));
    }
    input.setAttribute('aria-describedby', [input.getAttribute('aria-describedby'), longNote.id].filter(Boolean).join(' '));
    area.append(longNote, form);
    // The chat in view's own last answer (WO-056), never another chat's.
    const context = ctx.usage?.context(ctx.ui.chatId) ?? null;
    const bar = contextBar(ctx, context);
    if (bar)
        area.append(bar);
    if (context) {
        const note = fitNote(context);
        if (note)
            area.append(h('p', { class: 'composer-caption context-fit', role: 'status' }, note));
    }
    return area;
}
/** What the model has written so far for the run working in this chat, as the broker counted it (#775). */
function writtenWords(ctx: AppContext): HTMLElement | null {
    const written = chatTurn(ctx, ctx.ui.chatId) === 'working' ? ctx.usage?.written(ctx.ui.chatId) ?? null : null;
    return written === null ? null : h('span', { class: 'turn-tokens' }, `· ${TOKENS.format(written)} tokens`);
}
/** Tokens, as the status line says them: 2.1K. */
const TOKENS = new Intl.NumberFormat('en', { notation: 'compact', maximumFractionDigits: 1 });
/** What the chat says when the model has gone a minute without replying (#872): Stop is beside it. */
export const QUIET_WORDS = 'No reply from the model for over a minute. If it seems stuck, Stop ends this answer.';
/** What the chat offers for the run in flight: Stop while it works, and, in the demo, Resume once it's paused. Connected to Hatchling a stopped run is over, so there's nothing to resume (WO-051). */
export function turnAction(mode: AppContext['state']['mode'], turn: AppContext['state']['turn']): 'stop' | 'resume' | null {
    if (turn === 'working')
        return 'stop';
    return mode !== 'live' && turn === 'interrupted' ? 'resume' : null;
}
/** The status line's own choice: Resume, in the demo, once a run is paused. Stop is the composer's button. */
function turnButton(ctx: AppContext): HTMLElement | null {
    return turnAction(ctx.state.mode, chatTurn(ctx, ctx.ui.chatId)) === 'resume' ? button('Resume', () => { void ctx.run({ type: 'turn.resume' }); }, { variant: 'link' }) : null;
}
/** Stop: a rounded square, filled (#777). */
function stopGlyph(): SVGSVGElement {
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    for (const [key, value] of Object.entries({ viewBox: '0 0 24 24', width: '24', height: '24', 'aria-hidden': 'true', focusable: 'false', class: 'glyph glyph-stop-square' }))
        svg.setAttribute(key, value);
    const square = document.createElementNS(svg.namespaceURI, 'rect');
    for (const [key, value] of Object.entries({ x: '5', y: '5', width: '14', height: '14', rx: '3.5', fill: 'currentColor' }))
        square.setAttribute(key, value);
    svg.append(square);
    return svg;
}
/** Enter, ↵, drawn as the app's icons are: the key Send stands for (#777). */
function enterGlyph(): SVGSVGElement {
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    for (const [key, value] of Object.entries({ viewBox: '0 0 24 24', width: '24', height: '24', fill: 'none', stroke: 'currentColor', 'stroke-width': '1.8', 'stroke-linecap': 'round', 'stroke-linejoin': 'round', 'aria-hidden': 'true', focusable: 'false', class: 'glyph glyph-enter' }))
        svg.setAttribute(key, value);
    for (const d of ['M19 5v7a3 3 0 0 1-3 3H5', 'm9 11-4 4 4 4']) {
        const path = document.createElementNS(svg.namespaceURI, 'path');
        path.setAttribute('d', d);
        svg.append(path);
    }
    return svg;
}
/** A ring showing `share` percent of the window used: its arc is the share; with no window known, an empty ring. */
function contextRing(share: number | null): SVGSVGElement {
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    for (const [key, value] of Object.entries({ viewBox: '0 0 20 20', width: '16', height: '16', 'aria-hidden': 'true', focusable: 'false', class: 'context-ring' }))
        svg.setAttribute(key, value);
    for (const [part, length] of [['track', 100], ['used', share ?? 0]] as const) {
        const circle = document.createElementNS(svg.namespaceURI, 'circle');
        for (const [key, value] of Object.entries({ cx: '10', cy: '10', r: '8', pathLength: '100', class: `context-ring-${part}`, 'stroke-dasharray': `${length} 100` }))
            circle.setAttribute(key, value);
        svg.append(circle);
    }
    if (share !== null && share >= 90)
        svg.classList.add('nearly-full');
    return svg;
}
/** The panel the ring opens: how full, what filled it, what's free, and how it's counted. */
function contextPanel(context: ContextUse): HTMLElement {
    const share = shareOf(context);
    const rows = contextRows(context);
    return h('div', { class: 'menu-popover window-use-panel', id: 'window-use-panel', role: 'group', 'aria-label': 'Context window' }, h('p', { class: 'window-use-panel-title' }, 'Context window'), h('p', { class: 'window-use-panel-headline' }, headline(context)), share === null || context.window === null ? null : h('meter', { min: 0, max: context.window, value: Math.min(context.tokens, context.window), 'aria-label': `Context used: ${share}%` }), rows.length ? h('dl', { class: 'window-use-panel-rows' }, ...rows.map(row => h('div', { class: `window-use-panel-row${row.about ? '' : ' exact'}` }, h('dt', {}, row.label), h('dd', {}, row.about ? `about ${row.tokens}` : row.tokens)))) : null, h('p', { class: 'window-use-panel-note' }, countedNote(context)));
}
/** Under the composer (WO-056): a ring for how full the chat's last answer got, once it has one, and the model's chip (#766). */
export function contextBar(ctx: AppContext, context: ContextUse | null): HTMLElement | null {
    const parts = [context === null ? null : contextMenu(context), modelChip(ctx, context?.model ?? null)].filter(part => part !== null);
    return parts.length === 0 ? null : h('div', { class: 'composer-caption context-bar' }, ...parts);
}
/** The ring, and the panel it opens. */
function contextMenu(context: ContextUse): HTMLElement {
    const share = shareOf(context);
    const exact = exactWords(context);
    const summary = h('summary', { class: 'context-ring-trigger', id: 'window-use-trigger', 'aria-label': `${exact}. Show what filled it.`, 'aria-expanded': 'false', 'aria-controls': 'window-use-panel', 'data-tooltip': exact }, contextRing(share), h('span', { class: 'context-ring-label' }, share === null ? `${context.tokens.toLocaleString('en')} tokens` : `${share}%`));
    const ring = h('details', { class: 'menu context-menu', id: 'window-use-menu' }, summary, contextPanel(context));
    // As every menu: the floating layer places it, and Escape or Tab closes it back to the ring.
    summary.addEventListener('click', (event) => {
        event.preventDefault();
        setFloatingMenuOpen(ring, !ring.open);
    });
    ring.addEventListener('keydown', (event) => {
        if (!ring.open || (event.key !== 'Escape' && event.key !== 'Tab'))
            return;
        if (event.key === 'Escape') {
            event.preventDefault();
            event.stopPropagation();
        }
        setFloatingMenuOpen(ring, false);
        summary.focus({ preventScroll: true });
    });
    return ring;
}
function dataUrl(file: File): Promise<string> {
    return new Promise((resolve, reject) => { const reader = new FileReader(); reader.onload = () => typeof reader.result === 'string' ? resolve(reader.result) : reject(new Error('The file could not be read.')); reader.onerror = () => reject(new Error('The file could not be read.')); reader.readAsDataURL(file); });
}
let importSerial = 0;
function chooseFile(ctx: AppContext, imageOnly: boolean): void {
    const chatId = ctx.ui.chatId;
    const input = h('input', { type: 'file', accept: imageOnly ? 'image/png,image/jpeg,image/webp' : '.md,.txt,.csv,.ts,.json,.pdf,image/png,image/jpeg,image/webp', multiple: true });
    input.addEventListener('change', () => importFiles(ctx, chatId, [...(input.files ?? [])]));
    input.click();
}
/** Attaches `files` to the draft in the demo's chat `chatId`. */
function importFiles(ctx: AppContext, chatId: string, files: readonly File[]): void {
    for (const file of fewEnough(ctx, files)) {
        const id = `local-import-${++importSerial}`;
        ctx.ui.fileImports.set(id, { id, chatId, file, phase: 'reading', error: '' });
        void importLocalFile(ctx, id);
    }
}
async function importLocalFile(ctx: AppContext, id: string): Promise<void> {
    const item = ctx.ui.fileImports.get(id);
    if (!item)
        return;
    item.phase = 'reading';
    item.error = '';
    ctx.render();
    const file = item.file;
    try {
        if (file.size > 2000000)
            throw new Error('Use a file under 2 MB.');
        const isImage = ['image/png', 'image/jpeg', 'image/webp'].includes(file.type);
        const isPdf = file.type === 'application/pdf' || file.name.toLowerCase().endsWith('.pdf');
        if (file.type.startsWith('image/') && !isImage)
            throw new Error('Use a PNG, JPEG or WebP image.');
        const format: ArtifactFormat = isImage ? 'image' : isPdf ? 'pdf' : file.name.endsWith('.md') ? 'markdown' : file.name.endsWith('.csv') ? 'csv' : 'text';
        const content = isImage || isPdf ? '' : await file.text();
        const asset = isImage || isPdf ? await dataUrl(file) : '';
        if (!ctx.ui.fileImports.has(id))
            return;
        const result = await ctx.run({ type: 'artifact.import', title: file.name, format, content, dataUrl: asset }, true);
        if (!ctx.ui.fileImports.has(id))
            return;
        if (!result.ok || !result.id)
            throw new Error(result.ok ? 'This file could not be prepared.' : result.message);
        if (!ctx.state.chats.some(chat => chat.id === item.chatId))
            throw new Error('The original chat is no longer available. The imported file remains in your library.');
        ctx.stageAttachment(item.chatId, result.id);
        ctx.ui.fileImports.delete(id);
        if (ctx.ui.chatId !== item.chatId)
            ctx.toast(`${file.name} was attached to the draft in its original chat.`);
    }
    catch (error: unknown) {
        if (ctx.ui.fileImports.has(id)) {
            item.phase = 'failed';
            item.error = error instanceof Error ? error.message : 'The file could not be read. Try again.';
        }
    }
    finally {
        ctx.render();
    }
}
function openVoice(ctx: AppContext, mode: 'note' | 'call' | 'dictation'): void {
    const body = h('div', { class: 'voice-preview' }, h('img', { src: ctx.state.settings.avatar || './media/hatchling-avatar.png', width: 112, height: 112, alt: 'hatchling' }), h('h3', {}, mode === 'call' ? 'A little more conversational' : mode === 'dictation' ? 'Say it in your own words' : 'Keep the sound of a thought'), h('p', { class: 'muted' }, 'Scripted voice preview · microphone is off'), h('div', { class: 'waveform', 'aria-hidden': 'true' }, ...Array.from({ length: 21 }, (_, i) => h('i', { style: `height:${12 + ((i * 17) % 35)}px` }))));
    const ref = ctx.dialogs.open(mode === 'call' ? 'Live voice call preview' : mode === 'dictation' ? 'Voice dictation preview' : 'Voice note preview', body);
    if (mode === 'dictation')
        body.append(h('p', {}, '“Keep Sunday open, and remind me to pack a book.”'), button('Use sample transcript', () => { ctx.ui.draft = 'Keep Sunday open, and remind me to pack a book.'; ctx.render(); ref.close(); document.getElementById('message-input')?.focus(); }, { variant: 'primary' }));
    if (mode === 'note')
        body.append(h('audio', { controls: true, src: './media/sample-audio.wav', 'aria-label': 'Sample audio note' }), button('Attach sample voice note', () => { ctx.ui.attachmentNames.push('audio'); ctx.render(); ref.close(); }, { variant: 'primary' }));
    if (mode === 'call') {
        const status = h('p', { class: 'voice-status', role: 'status' }, 'Ready for a short sample update.');
        body.append(status);
        body.append(button('Play sample progress', () => {
            const text = 'I’m keeping Sunday open and checking the plan. Nothing will be booked without your review.';
            status.textContent = text;
            if ('speechSynthesis' in window) {
                const localVoice = window.speechSynthesis.getVoices().find((voice) => voice.localService && voice.lang.startsWith('en'));
                if (localVoice) {
                    const utterance = new SpeechSynthesisUtterance(text);
                    utterance.voice = localVoice;
                    window.speechSynthesis.speak(utterance);
                }
                else
                    ctx.toast('No local voice is available. The sample progress is shown as text.');
            }
        }, { icon: 'volume' }), button('End call · keep result in chat', () => {
            if ('speechSynthesis' in window)
                window.speechSynthesis.cancel();
            void ctx.run({ type: 'chat.send', chatId: ctx.ui.chatId, text: 'Keep the packing list simple and Sunday open.' }, true);
            ref.close();
        }, { icon: 'phone', variant: 'danger' }));
        ref.element.addEventListener('close', () => {
            if ('speechSynthesis' in window)
                window.speechSynthesis.cancel();
        });
    }
}
