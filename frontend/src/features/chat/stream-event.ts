// A notice, error, run or device line in a chat, as the chat shows it.
import type { AppContext } from '../../app/context.js';
import type { DeepReadonly, Message } from '../../protocol/models.js';
import { h } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { button } from '../../components/ui.js';
import { revealedRun } from '../approvals/fields.js';
import { givenFileDetail } from './file-in.js';
import { offeredFileDetail, offeredFolderDetail } from './file-out.js';
/**
 * The line, with what it's about: a file given or offered, its evidence.
 * A notice can carry words a memory or the agent gave ("Remembered: …"),
 * so each hidden character in it shows as its code point.
 */
export function streamEvent(ctx: AppContext, message: Extract<DeepReadonly<Message>, {
    readonly text: string;
    readonly evidenceId: string | null;
}>): HTMLElement {
    const evidenceId = message.evidenceId;
    const name = message.kind === 'device' ? 'device' : message.kind === 'error' ? 'warning' : 'run';
    return h('div', { class: `stream-event ${message.kind}` }, icon(name, 16), h('div', {}, h('p', {}, revealedRun(message.text)), givenFileDetail(ctx, message), offeredFileDetail(ctx, message), offeredFolderDetail(ctx, message), evidenceId ? button('View evidence', () => ctx.openThread(evidenceId), { variant: 'link' }) : null));
}
