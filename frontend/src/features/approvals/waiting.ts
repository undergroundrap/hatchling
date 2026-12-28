// Says each card that waits for the owner, to who hears the page rather than
// sees it (#1086). The page is drawn anew at every change, so what's said is
// kept outside it: a card's words are put there once, and stay as they are
// until it's answered, whatever chat is opened meanwhile. So is a message that
// waits for the owner's word on a file with a secret, a file that waits for
// their yes (#1525), and where files on their way with a message are (#612).
import type { AppContext } from '../../app/context.js';
import { h } from '../../components/dom.js';
import { domainPending } from './domain.js';
import { revealedText } from './fields.js';
import { trayProgress, waitingMessage } from '../chat/file-in.js';
import { WAITING_TITLE, otherWaiting, waitingDetail } from '../chat/file-waits.js';
interface Said {
    readonly words: string;
    readonly node: HTMLElement;
}
const sentence = (text: string): string => /[.!?…]$/.test(text) ? text : `${text}.`;
export class WaitingCards {
    readonly root = h('div', { id: 'waiting-cards', class: 'sr-only', 'aria-live': 'polite' });
    private readonly said = new Map<string, Said>();
    /** Says the cards that weren't yet, or whose words changed, and forgets those that no longer wait. */
    say(ctx: AppContext): void {
        const message = waitingMessage(ctx);
        const progress = trayProgress(ctx);
        const waiting = [
            ...[...ctx.approvals.pending().map(item => ({ id: item.id, chatId: item.chatId, title: item.title, detail: item.description })), ...domainPending(ctx)].map(item => ({ id: item.id, chatId: item.chatId, words: `Task approval needed. ${sentence(item.title)} ${sentence(item.detail)}` })),
            ...(message === null ? [] : [{ id: message.id, chatId: message.chatId, words: `${sentence(message.title)} ${message.detail}` }]),
            ...otherWaiting(ctx).map(file => ({ id: file.id, chatId: file.chatId, words: `${WAITING_TITLE}. ${waitingDetail(ctx, file)}` })),
            ...(progress === '' ? [] : [{ id: 'files-progress', chatId: ctx.tray?.chatId ?? '', words: progress }]),
        ];
        for (const [id, { node }] of this.said)
            if (!waiting.some(item => item.id === id)) {
                node.remove();
                this.said.delete(id);
            }
        // Out of reach behind a dialog, as the card is: said once it closes.
        if (document.querySelector('dialog:modal'))
            return;
        for (const item of waiting) {
            const words = revealedText(item.words);
            const before = this.said.get(item.id);
            if (before?.words === words)
                continue;
            before?.node.remove();
            const chat = item.chatId === ctx.ui.chatId && ctx.ui.route === 'chat' ? undefined : ctx.state.chats.find(each => each.id === item.chatId);
            const node = h('p', {}, chat ? `${words} In ${sentence(chat.title)}` : words);
            this.said.set(item.id, { words, node });
            this.root.append(node);
        }
    }
}
