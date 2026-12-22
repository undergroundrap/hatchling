// A file or folder the agent gave the owner, as the chat shows it (WO-041,
// #521): the demo's file card, with how it's named, its size, and Download of
// the Library's copy in its menu; under it, that it came from the agent's
// computer and what opening it can do. A text file's card opens a look inside
// it (file-look.ts), read only as the owner presses it. Never a link to it.
import type { AppContext } from '../../app/context.js';
import type { DeepReadonly, Message } from '../../protocol/models.js';
import type { AgentFile, AgentFilesPort, AgentFolder, GivenCard } from '../../session/agent-files.js';
import { h } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { menu } from '../../components/ui.js';
import { caution, leftOutWords } from '../../session/agent-files.js';
import { lookable } from '../../session/file-look.js';
import { sizeWords } from '../../session/inbox.js';
import { lookBox, lookOpen, namedWords, tooBigWords } from './file-look.js';
import { extensionLabel } from './message-actions.js';
/** Downloads `file`, and says how it went. */
export function downloadFile(ctx: AppContext, port: AgentFilesPort, file: {
    readonly id: string;
}): void {
    void port.download(file.id).then(result => ctx.toast(result.message, !result.ok));
}
/** The card of a file or folder, as the demo draws an attachment's: `open`, what's known of it, and the menu that downloads it. */
function documentCard(ctx: AppContext, port: AgentFilesPort, item: {
    readonly id: string;
    readonly name: string;
}, open: HTMLElement, download: string, under: readonly (HTMLElement | null)[]): HTMLElement {
    const busy = port.downloading(item.id);
    const more = menu(`File options for ${item.name}`, [{ label: download, icon: 'download', disabled: busy, action: () => downloadFile(ctx, port, item) }]);
    // By its own id it stays open, and keeps the keyboard, as the chat is drawn anew.
    more.setAttribute('id', `given-menu-${item.id}`);
    return h('article', { class: 'given-card', 'aria-label': item.name, 'data-given': item.id }, h('div', { class: 'native-file-card attachment-card' }, open, more), ...under, busy ? h('p', { class: 'given-file-detail', role: 'status' }, 'Downloading…') : null);
}
/** The picture at a card's start: the file's ending on it, or a folder. */
function glyph(name: string | null): HTMLElement {
    return h('span', { class: `native-file-glyph${name === null ? ' folder' : ''}`, 'aria-hidden': 'true' }, icon(name === null ? 'folder' : 'file', 32), name === null ? null : h('small', {}, extensionLabel(name) ?? ''));
}
/** The card of a file the agent gave. A text file's opens a look inside it. */
function fileCard(ctx: AppContext, port: AgentFilesPort, file: AgentFile): HTMLElement {
    const box = `look-${file.id}`;
    const look = port.look(file.id);
    const known = `${namedWords(file.name)} · ${sizeWords(file.bytes)}`;
    const copy = [h('strong', {}, file.name), h('span', { class: 'native-file-type' }, known)];
    const canLook = lookable(file) === 'yes';
    const isOpen = lookOpen(look);
    const open = canLook
        ? h('button', { class: 'native-file-open', type: 'button', id: `${box}-open`, 'aria-label': `Look inside ${file.name}`, 'aria-description': known, 'aria-expanded': isOpen, 'aria-controls': box, 'data-focus-next': 'main' }, glyph(file.name), h('span', { class: 'row-copy' }, ...copy, h('span', { class: 'native-file-look' }, 'Look inside', icon('chevron', 14))))
        : h('div', { class: 'native-file-open' }, glyph(file.name), h('span', { class: 'row-copy' }, ...copy));
    if (canLook)
        open.addEventListener('click', () => {
            ctx.stayInChat(!isOpen);
            if (isOpen)
                port.closeLook(file.id);
            else
                void port.openLook(file.id);
        });
    const tooBig = tooBigWords(file);
    return documentCard(ctx, port, file, open, 'Download', [canLook ? lookBox(box, file.name, look) : null, h('p', { class: 'given-file-detail' }, `From the agent’s computer. ${caution(file.name)}${tooBig === null ? '' : ` ${tooBig}`}`)]);
}
/** The card of a folder the agent gave: its files, its size, and what its walk left out. */
function folderCard(ctx: AppContext, port: AgentFilesPort, folder: AgentFolder): HTMLElement {
    const leftOut = leftOutWords(folder.leftOut);
    const open = h('div', { class: 'native-file-open' }, glyph(null), h('span', { class: 'row-copy' }, h('strong', {}, folder.name), h('span', { class: 'native-file-type' }, `Folder · ${filesWords(folder.files)} · ${sizeWords(folder.bytes)}`)));
    return documentCard(ctx, port, folder, open, 'Download as .zip', [h('p', { class: 'given-file-detail' }, `From the agent’s computer.${leftOut === '' ? '' : ` ${leftOut}`}`)]);
}
/**
 * What the chat shows beside the broker's word that the agent gave a file:
 * where it came from, what opening it can do, and Download. Nothing for any
 * other message, or with no Library to ask.
 */
export function offeredFileDetail(ctx: AppContext, message: DeepReadonly<Message>): HTMLElement | null {
    const port = ctx.agentFiles;
    if (port === undefined || message.kind !== 'notice')
        return null;
    const file = port.offered(message.id);
    if (file === undefined)
        return null;
    if (file.removed)
        return h('p', { class: 'given-file-detail' }, 'Removed from Hatchling’s Library since.');
    return fileCard(ctx, port, file);
}
/** How many files, in words. */
function filesWords(files: number): string {
    return files === 1 ? '1 file' : `${files} files`;
}
/** What the chat shows of one thing the agent gave, as the Library says it now. */
function givenCard(ctx: AppContext, port: AgentFilesPort, card: GivenCard): HTMLElement {
    switch (card.kind) {
        case 'file':
            return fileCard(ctx, port, card.file);
        case 'folder':
            return folderCard(ctx, port, card.folder);
        case 'removed':
            return h('p', { class: 'given-file-detail' }, h('code', { class: 'given-file-inbox-name' }, card.removed.name), card.removed.folder ? ` · a folder of ${filesWords(card.removed.files)}. Removed from Hatchling’s Library since.` : ' · Removed from Hatchling’s Library since.');
    }
}
/**
 * What the agent gave in the reply `message`, by the run that wrote it,
 * from the Library: after a restart too. Nothing for any other message, or
 * with no Library to ask.
 */
export function givenInReply(ctx: AppContext, message: DeepReadonly<Message>): HTMLElement | null {
    const port = ctx.agentFiles;
    if (port === undefined || message.role !== 'agent')
        return null;
    const cards = port.givenIn(message.id);
    return cards.length === 0 ? null : h('div', { class: 'given-in-reply' }, ...cards.map(card => givenCard(ctx, port, card)));
}
/**
 * What the open conversation gave in replies the chat doesn't show: kept
 * apart, under no reply, so none reads as another's.
 */
export function givenElsewhere(ctx: AppContext): HTMLElement | null {
    const port = ctx.agentFiles;
    if (port === undefined)
        return null;
    const cards = port.givenElsewhere();
    if (cards.length === 0)
        return null;
    return h('div', { class: 'stream-event notice', 'data-chat-part': 'given-elsewhere' }, icon('file', 16), h('div', {}, h('p', {}, 'Given in this conversation, not under a reply shown here.'), ...cards.map(card => givenCard(ctx, port, card))));
}
/**
 * What the chat shows beside the broker's word that the agent gave a
 * folder: where it came from, and its files. Nothing for any other message.
 */
export function offeredFolderDetail(ctx: AppContext, message: DeepReadonly<Message>): HTMLElement | null {
    const port = ctx.agentFiles;
    if (port === undefined || message.kind !== 'notice')
        return null;
    const folder = port.offeredFolder(message.id);
    if (folder === undefined)
        return null;
    if (folder.removed)
        return h('p', { class: 'given-file-detail' }, 'Removed from Hatchling’s Library since.');
    return folderCard(ctx, port, folder);
}
