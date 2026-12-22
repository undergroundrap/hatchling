// A block of code in the agent's answer (#521): in a frame of its own that
// scrolls sideways, with Copy, and Download through the Library's own save.
// Its words are the agent's: set as text, and saved only on the owner's
// click. So is what its fence says of it, shown whole as the frame's label,
// in the face of code; but it can't name the file.
import type { AppContext } from '../../app/context.js';
import type { MarkdownOptions } from '../../components/markdown.js';
import type { DeepReadonly, Message } from '../../protocol/models.js';
import { codeKind } from '../../components/code-kind.js';
import { h } from '../../components/dom.js';
import { button, markdown } from '../../components/ui.js';
import { revealedText } from '../approvals/fields.js';
import { copyWords } from './message-actions.js';
/** One block, the `place`th of the message `messageId`: by which a redraw keeps the keyboard's place, and how far it's scrolled. */
export function codeBlock(ctx: AppContext, messageId: string, place: number, info: string, text: string): HTMLElement {
    const { name, file } = codeKind(info);
    const written = revealedText(info);
    const label = name ?? (written.trim() === '' ? 'Text' : h('code', {}, written));
    const id = `code-${messageId}-${place}`;
    const port = ctx.agentFiles;
    const copy = button('Copy', () => copyWords(ctx, text, 'Copy code', 'Code to copy'), { variant: 'ghost', icon: 'copy', id: `${id}-copy` });
    copy.setAttribute('aria-label', 'Copy code');
    const download = port === undefined ? null : button('Download', () => {
        const saved = port.saveText(file, text);
        ctx.toast(saved.message, !saved.ok);
    }, { variant: 'ghost', icon: 'download', id: `${id}-download` });
    download?.setAttribute('aria-label', `Download code as ${file}`);
    return h('div', { class: 'code-block' }, h('div', { class: 'code-block-bar' }, h('span', { class: 'code-block-label' }, label), copy, download), h('div', { class: 'code-block-text', id: `${id}-text`, role: 'group', tabindex: 0, 'aria-label': `Code, ${typeof label === 'string' ? label : written}`, 'data-scroll': `${id}-text` }, h('pre', {}, h('code', {}, text))));
}
/**
 * Words said in a chat, sent or not yet: the only way the chat draws any as Markdown. Connected to Hatchling they're the
 * agent's, or may quote it, so no part of them is a link: `[label](target)` is shown as it's written.
 */
export function chatWords(ctx: AppContext, text: string, options: Pick<MarkdownOptions, 'codeBlock'> = {}): HTMLElement {
    return markdown(text, false, { ...options, links: ctx.state.mode === 'scripted' });
}
/** A text message's words. Connected to Hatchling, each block of code in an answer has its frame. */
export function messageWords(ctx: AppContext, message: DeepReadonly<Extract<Message, {
    kind: 'text';
}>>): HTMLElement {
    if (ctx.state.mode !== 'live' || message.role !== 'agent')
        return chatWords(ctx, message.text);
    let place = 0;
    return chatWords(ctx, message.text, { codeBlock: (info, text) => codeBlock(ctx, message.id, place++, info, text) });
}
