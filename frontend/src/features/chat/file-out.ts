// A file or folder the agent gave the owner, as the chat shows it (WO-041,
// #521): the demo's file card, with how it's named, its size, and Download of
// the Library's copy, on it and in its menu; under it, that it came from the
// agent's computer and what opening it can do. A text file's card opens a look
// inside it (file-look.ts), read only as the owner presses it. Never a link to it.
import type { AppContext } from '../../app/context.js';
import type { DeepReadonly, Message } from '../../protocol/models.js';
import type { AgentFile, AgentFilesPort, AgentFolder, GivenCard } from '../../session/agent-files.js';
import { h } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { button, menu } from '../../components/ui.js';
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
/** The card of a file or folder, as the demo draws an attachment's: its picture, what's known of it, its presses, `look` first, and the menu. */
function documentCard(ctx: AppContext, port: AgentFilesPort, item: {
    readonly id: string;
    readonly name: string;
}, picture: HTMLElement, known: string, download: string, look: HTMLElement | null, under: readonly (HTMLElement | null)[]): HTMLElement {
    const busy = port.downloading(item.id);
    // Pressed again while it downloads, it says so: it stays there, and keeps the keyboard.
    const save = button(download, () => downloadFile(ctx, port, item), { icon: 'download', variant: 'link', id: `given-download-${item.id}`, className: 'given-press' });
    save.setAttribute('aria-label', `${download}: ${item.name}`);
    const more = menu(`File options for ${item.name}`, [{ label: download, icon: 'download', disabled: busy, action: () => downloadFile(ctx, port, item) }]);
    // By its own id it stays open, and keeps the keyboard, as the chat is drawn anew.
    more.setAttribute('id', `given-menu-${item.id}`);
    return h('article', { class: 'given-card', 'aria-label': item.name, 'data-given': item.id }, h('div', { class: 'native-file-card attachment-card' }, h('div', { class: 'native-file-open' }, picture, h('div', { class: 'row-copy' }, h('strong', {}, item.name), h('span', { class: 'native-file-type' }, known), h('div', { class: 'given-presses' }, look, save))), more), ...under, busy ? h('p', { class: 'given-file-detail', role: 'status' }, 'Downloading…') : null);
}
/** The picture at a card's start: the file's ending on it, or a folder. */
export function glyph(name: string | null): HTMLElement {
    return h('span', { class: `native-file-glyph${name === null ? ' folder' : ''}`, 'aria-hidden': 'true' }, icon(name === null ? 'folder' : 'file', 32), name === null ? null : h('small', {}, extensionLabel(name) ?? ''));
}
/** The card of a file the agent gave. A text file's opens a look inside it. */
function fileCard(ctx: AppContext, port: AgentFilesPort, file: AgentFile): HTMLElement {
    const box = `look-${file.id}`;
    const look = port.look(file.id, 'chat');
    const known = `${namedWords(file.name)} · ${sizeWords(file.bytes)}`;
    const canLook = lookable(file) === 'yes';
    const isOpen = lookOpen(look);
    const press = (): void => {
        ctx.stayInChat(box);
        if (isOpen)
            port.closeLook(file.id, 'chat');
        else
            void port.openLook(file.id, 'chat');
    };
    const open = canLook ? button('Look inside', press, { variant: 'link', id: `${box}-open`, className: 'given-press given-look' }) : null;
    for (const [name, value] of Object.entries({ 'aria-label': `Look inside ${file.name}`, 'aria-description': known, 'aria-expanded': String(isOpen), 'aria-controls': box, 'data-focus-next': 'main' }))
        open?.setAttribute(name, value);
    open?.append(icon('chevron', 14));
    const tooBig = tooBigWords(file);
    return documentCard(ctx, port, file, glyph(file.name), known, 'Download', open, [canLook ? lookBox(box, file.name, look) : null, h('p', { class: 'given-file-detail' }, `From the agent’s computer. ${caution(file.name)}${tooBig === null ? '' : ` ${tooBig}`}`)]);
}
/** The card of a folder the agent gave: its files, its size, and what its walk left out. */
function folderCard(ctx: AppContext, port: AgentFilesPort, folder: AgentFolder): HTMLElement {
    const leftOut = leftOutWords(folder.leftOut);
    return documentCard(ctx, port, folder, glyph(null), `Folder · ${filesWords(folder.files)} · ${sizeWords(folder.bytes)}`, 'Download as .zip', null, [h('p', { class: 'given-file-detail' }, `From the agent’s computer.${leftOut === '' ? '' : ` ${leftOut}`}`)]);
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
