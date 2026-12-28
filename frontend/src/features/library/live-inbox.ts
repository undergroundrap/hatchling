// The files the owner gave the agent, as its inbox holds them (WO-041), on the
// Library page in the demo's own cards (#526): each by the inbox's own name,
// with its size, and taken out from here. The page is drawn again on every
// change the app publishes, so nothing here draws it.
import type { AppContext } from '../../app/context.js';
import type { InboxEntry, InboxPort, InboxState } from '../../session/inbox.js';
import { h } from '../../components/dom.js';
import { isConnected, listStanding } from '../connection/standing.js';
import { icon } from '../../components/icons.js';
import { button, emptyState } from '../../components/ui.js';
import type { SearchResult } from '../search/search-model.js';
import { isInboxName, sizeWords } from '../../session/inbox.js';
import { removeFile } from '../chat/file-in.js';
import { waitingCard, waitingWhy } from '../chat/file-waits.js';
import { extensionLabel } from '../chat/message-actions.js';
import { libraryCard } from './library-card.js';
/** The files of an inbox that was read, newest first: only those by a name the inbox gives. */
function inboxFiles(state: Extract<InboxState, {
    kind: 'read';
}>): InboxEntry[] {
    return state.files.filter(file => isInboxName(file.name)).toReversed();
}
/** How many files wait for the owner's yes, kept apart from the inbox, and how many more can't be read, which no answer is asked for: nothing when none does. */
function waitingSummary(port: InboxPort): string {
    const [waiting, unread] = [port.waiting().length, port.waitingUnread()];
    return `${waiting === 0 ? '' : ` ${waiting === 1 ? '1 file waits' : `${waiting} files wait`} for your yes, out of the agent’s reach.`}${unread === 0 ? '' : ` ${unreadWords(waiting, unread)}`}`;
}
/** What's said of the `unread` that Hatchling can't read now, beside `waiting` it can. */
function unreadWords(waiting: number, unread: number): string {
    const more = waiting === 0 ? '' : ' more';
    return `${unread === 1 ? `One${more} file that waited` : `${unread}${more} files that waited`} for your yes can’t be read now. The agent can’t reach ${unread === 1 ? 'it' : 'them'}.`;
}
/** The inbox in a few words, here and in Settings: how many files and their size, or why it can't say, and how many wait for the owner's yes. */
export function inboxSummary(port: InboxPort): string {
    return `${inboxCount(port)}${waitingSummary(port)}`;
}
function inboxCount(port: InboxPort): string {
    const state = port.current();
    if (state.kind === 'unread')
        return 'Reading the agent’s inbox…';
    if (state.kind === 'failed')
        return state.detail;
    const files = inboxFiles(state);
    if (files.length === 0)
        return 'No files.';
    return `${files.length === 1 ? '1 file' : `${files.length} files`}, ${sizeWords(files.reduce((all, file) => all + file.bytes, 0))}.`;
}
/** What the search looks through of the files the owner gave the agent: none until they're listed. */
export function inboxResults(port: InboxPort | undefined): SearchResult[] {
    const state = port?.current();
    return state?.kind !== 'read' ? [] : inboxFiles(state).map(file => ({
        id: file.name, kind: 'inbox', title: file.name, time: 'Library',
        preview: `You gave the agent this file, ${sizeWords(file.bytes)}`, icon: 'file',
    }));
}
/** Takes the owner to the file `name` on the Library page of what they gave the agent: nothing opens one, so the keyboard goes to its card's menu. */
export function showInboxFile(ctx: AppContext, name: string): void {
    ctx.navigate('library', 'inbox');
    const card = [...document.querySelectorAll<HTMLElement>('[data-inbox]')].find(each => each.dataset['inbox'] === name);
    if (card === undefined) {
        ctx.toast('It isn’t in the agent’s inbox any more.', true);
        return;
    }
    card.scrollIntoView({ block: 'center' });
    card.querySelector('summary')?.focus({ preventScroll: true });
}
function fileCard(ctx: AppContext, port: InboxPort, file: InboxEntry): HTMLElement {
    const badge = extensionLabel(file.name) ?? 'FILE';
    const card = libraryCard({
        title: file.name, sub: `${badge} · ${sizeWords(file.bytes)}`,
        preview: [h('div', { class: 'audio-thumb given-thumb' }, icon('file', 48), h('span', {}, badge))], previewClass: 'preview-given',
        typeIcon: 'file', typeClass: 'given', className: 'given', attributes: { 'data-inbox': file.name, 'data-motion': `inbox-${file.name}` },
        // Hatchling reads these for the agent alone: nothing here opens one.
        openable: false, openLabel: '', onOpen: () => undefined, selecting: false, selected: false,
        menuLabel: `Actions for ${file.name}`,
        actions: [{ label: 'Remove', icon: 'trash', danger: true, action: () => removeFile(ctx, port, file.name) }],
    });
    // Removed, the card goes with its menu: the keyboard goes on from the page.
    card.querySelector('summary')?.setAttribute('data-focus-next', 'main');
    return card;
}
/** Where the keyboard goes for the file `id` that waits, on the Library page. */
export function waitingId(id: string): string {
    return `waiting-${id}-in-library`;
}
/** The files that wait for the owner's yes, with their answers: first on the page, whatever its search looks for, and though the inbox couldn't be read. */
function waitingFiles(ctx: AppContext, port: InboxPort): HTMLElement[] {
    const files = port.waiting();
    const unread = port.waitingUnread();
    const isFailed = isConnected(ctx) && port.waitingFailed();
    if (files.length + unread === 0 && !isFailed)
        return [];
    const again = unread === 0 && !isFailed ? null : h('p', { class: 'muted text-small' }, ...(unread === 0 ? [] : [`${unreadWords(files.length, unread)} You can give ${unread === 1 ? 'the file' : 'each'} again. `]), ...(isFailed ? [`Hatchling couldn’t say ${files.length + unread === 0 ? 'whether any file waits' : 'which files wait now'}. `] : []), button('Look again', () => { void port.refresh(); }, { variant: 'link', id: 'waiting-refresh' }));
    return [h('section', { class: 'waiting-files', 'aria-label': 'Files waiting for your yes' }, h('h2', {}, 'Waiting for your yes'), files.length === 0 ? null : h('p', { class: 'muted text-small' }, waitingWhy(files.length)), ...files.map(file => waitingCard(ctx, port, file, 'library', false)), again)];
}
/** What the Library page shows of the files the owner gave: those that wait for their yes, then the inbox's. */
export function liveInbox(ctx: AppContext, port: InboxPort): HTMLElement[] {
    return [...waitingFiles(ctx, port), ...inboxBlocks(ctx, port)];
}
/** The inbox's files for the Library page, newest first, those the page's search finds; nothing yet, said with where they come from. */
function inboxBlocks(ctx: AppContext, port: InboxPort): HTMLElement[] {
    const state = port.current();
    if (state.kind !== 'read') {
        const standing = isConnected(ctx) ? listStanding(ctx, { name: 'files', listed: state.kind, shown: false, kind: 'library', layout: ctx.ui.libraryLayout, again: () => port.refresh().then(() => port.current().kind === 'read'), id: 'inbox-retry', detail: state.kind === 'failed' ? state.detail : '' }) : null;
        return standing === null ? [] : [standing];
    }
    const files = inboxFiles(state);
    const reread = button('Refresh', () => { void port.refresh(); }, { variant: 'link', id: 'inbox-refresh' });
    const blocks: HTMLElement[] = [
        h('p', { class: 'muted text-small given-standing' }, inboxCount(port), ' ', reread),
        h('p', { class: 'muted text-small given-provenance' }, 'The agent can read these, and can’t change them. It finds them in /workspace/inbox on its own computer.'),
    ];
    if (files.length === 0 && port.waiting().length + port.waitingUnread() > 0)
        return blocks;
    if (files.length === 0) {
        const empty = emptyState('paperclip', 'Nothing yet.', 'Files you give Hatchling in the main chat show here.');
        empty.append(button('Go to the chat', () => ctx.navigate('chat', 'main'), { variant: 'ghost' }));
        return [...blocks, empty];
    }
    const sought = ctx.ui.navSearch.trim().toLowerCase();
    const found = files.filter(file => file.name.toLowerCase().includes(sought));
    if (found.length === 0)
        return [...blocks, emptyState('search', 'No file here matches your search.')];
    return [...blocks, h('div', { class: `${ctx.ui.libraryLayout === 'grid' ? 'artifact-grid' : 'artifact-list'} given-cards` }, ...found.map(file => fileCard(ctx, port, file)))];
}
