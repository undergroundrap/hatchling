// A look inside a file the agent gave (#521), as the chat's card and the
// Library's dialog show it: the start of a text file, once the owner asks.
// The words are the agent's, so they're set as text, in a box of their own
// that says so above it; never as HTML or Markdown, and every hidden
// character as its code point.
import type { AgentFile } from '../../session/agent-files.js';
import type { Look } from '../../session/file-look.js';
import { h } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { revealedText } from '../approvals/fields.js';
import { LOOK_BYTES, lookable } from '../../session/file-look.js';
import { sizeWords } from '../../session/inbox.js';
import { extensionLabel } from './message-actions.js';
/** What's said of a file's kind: how it's named, never what it is. */
export function namedWords(name: string): string {
    const ending = extensionLabel(name);
    return ending === undefined ? 'File' : `Named .${ending.toLowerCase()}`;
}
/** What's said of a text file too big to look inside; none for any other. */
export function tooBigWords(file: AgentFile): string | null {
    return lookable(file) === 'too_big' ? `Too big to look inside: the limit is ${sizeWords(LOOK_BYTES)}.` : null;
}
/** Whether a look is open: one that failed isn't, so the same press asks again. */
export function lookOpen(look: Look | undefined): boolean {
    return look !== undefined && look.kind !== 'failed';
}
/** What `look` shows of the file `name`, its parts known by `id` so that a redraw keeps the place in it. */
export function lookParts(id: string, name: string, look: Look | undefined): HTMLElement[] {
    switch (look?.kind) {
        case undefined:
            return [];
        case 'reading':
            return [h('p', { class: 'file-look-note', role: 'status' }, 'Reading and checking it…')];
        case 'failed':
            return [h('p', { class: 'file-look-note failed', role: 'status' }, icon('warning', 14), h('span', {}, look.detail))];
        case 'nothing':
            return [h('p', { class: 'file-look-note', role: 'status' }, look.detail)];
        case 'shown':
            return [
                h('p', { class: 'file-look-label' }, icon('eye', 14), h('span', {}, `Preview of a file from the agent. ${look.cut ? 'Only its start is shown.' : 'All of it is shown.'}`)),
                // Never read out as it comes, though the chat around it is.
                h('div', { class: 'file-look-text', id: `${id}-text`, role: 'group', tabindex: 0, 'aria-label': `Preview of ${name}, a file from the agent`, 'aria-live': 'off', 'data-scroll': `${id}-text`, 'data-focus-next': 'main' }, h('pre', {}, revealedText(look.text))),
            ];
    }
}
/** The place under a file's card, or in its dialog, where a look inside it shows. */
export function lookBox(id: string, name: string, look: Look | undefined): HTMLElement {
    // What it shows is for the chat's place too: only a look with something in it holds the chat where it is.
    return h('div', { class: 'file-look', id, 'data-look': look?.kind }, ...lookParts(id, name, look));
}
