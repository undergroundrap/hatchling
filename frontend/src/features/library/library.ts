import { appendContentState } from '../../components/content-state.js';
import { loadingImage } from '../../components/loading-image.js';
import { renderSystem } from './system.js';
import type { AppContext, LibraryFilter } from '../../app/context.js';
import type { Artifact, ArtifactFormat, DeepReadonly, IconName } from '../../protocol/models.js';
import { canPublish } from '../../presentation/format.js';
import { isFormat } from '../../presentation/format.js';
import { h, valueOf } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { button, emptyState, field, markdown, pill, selectField } from '../../components/ui.js';
import { layoutButton, libraryCard, type CardParts } from './library-card.js';
import { liveInbox } from './live-inbox.js';
import { endChoosing, liveLibrary, liveLibraryActions, liveLibraryOf, searchNote, unsorted } from './live-library.js';
import { connectionNote } from '../connection/standing.js';
/** What only the demo's Library holds. */
const DEMO_ONLY: ReadonlySet<LibraryFilter> = new Set(['web', 'videos', 'audio', 'system', 'trash']);
/** Whether the Library offers `filter`: a real install offers only what it can hold (#611). */
export function offersFilter(live: boolean, filter: LibraryFilter): boolean { return live ? !DEMO_ONLY.has(filter) : filter !== 'inbox'; }
/** Whether this install's Library offers `filter`: the agent's inbox only where there is one. */
export function offersView(ctx: AppContext, filter: LibraryFilter): boolean { return offersFilter(ctx.state.mode === 'live', filter) && (filter !== 'inbox' || ctx.inbox !== undefined); }
/** The view the Library shows: the one asked for, or everything where that isn't offered. */
export function libraryView(ctx: AppContext): LibraryFilter { return offersView(ctx, ctx.ui.libraryFilter) ? ctx.ui.libraryFilter : 'all'; }
export const libraryNames: Record<LibraryFilter, string> = { all: 'All artifacts', documents: 'Documents', web: 'Web artifacts', images: 'Images', videos: 'Videos', audio: 'Podcasts & audio', system: 'System files', trash: 'Trash', inbox: 'Given to the agent' };
export function artifactIcon(format: ArtifactFormat): IconName { return format === 'image' ? 'image' : format === 'video' ? 'video' : format === 'audio' ? 'audio' : format === 'html' ? 'globe' : format === 'app' ? 'library' : 'file'; }
function matches(item: DeepReadonly<Artifact>, filter: LibraryFilter): boolean {
    if (filter === 'trash')
        return item.trashUntil !== null;
    if (item.trashUntil !== null)
        return false;
    switch (filter) {
        case 'documents': return item.kind === 'document';
        case 'web': return item.kind === 'page' || item.kind === 'app';
        case 'images': return item.format === 'image';
        case 'videos': return item.format === 'video';
        case 'audio': return item.format === 'audio';
        default: return item.kind !== 'media';
    }
}
export function renderLibrary(ctx: AppContext): HTMLElement {
    const filter = libraryView(ctx);
    if (filter === 'system')
        return renderSystem(ctx);
    if (filter === 'inbox' && ctx.inbox !== undefined) {
        // Choosing the agent's files ends where they aren't shown.
        if (ctx.agentFiles !== undefined)
            endChoosing(ctx, ctx.agentFiles);
        return h('div', { class: 'page wide-page library-page' }, h('header', { class: 'page-header' }, h('h1', {}, libraryNames.inbox), h('div', { class: 'page-actions' }, layoutButton(ctx))), connectionNote(ctx, ctx.inbox.current().kind === 'read'), searchNote(ctx), h('section', { class: 'given-library', 'aria-label': 'Files you gave the agent' }, ...liveInbox(ctx, ctx.inbox)));
    }
    const items = ctx.state.artifacts.filter((item) => matches(item, filter) && item.title.toLowerCase().includes(ctx.ui.navSearch.toLowerCase())).toSorted((a, b) => Number(b.pinned) - Number(a.pinned) || (ctx.ui.librarySort === 'title' ? a.title.localeCompare(b.title) : b[ctx.ui.librarySort].localeCompare(a[ctx.ui.librarySort])));
    const sortOptions = [
        { value: 'opened' as const, label: 'Last opened' },
        { value: 'created' as const, label: 'Last created' },
        { value: 'title' as const, label: 'Title' },
    ];
    const currentSort = sortOptions.find((option) => option.value === ctx.ui.librarySort) ?? { value: 'opened' as const, label: 'Last opened' };
    const sort = h('details', { class: 'menu library-sort-menu' });
    const sortSummary = h('summary', { class: 'sort-trigger', 'aria-label': `Sort artifacts: ${currentSort.label}`, 'aria-haspopup': 'menu' }, h('span', {}, currentSort.label), icon('chevron', 14));
    const sortPopover = h('div', { class: 'menu-popover sort-menu-popover', role: 'menu', 'aria-label': 'Sort artifacts' });
    for (const option of sortOptions) {
        const selected = option.value === ctx.ui.librarySort;
        const control = h('button', { type: 'button', class: `button ghost sort-menu-option ${selected ? 'selected' : ''}`, role: 'menuitemradio', 'aria-checked': String(selected) }, h('span', { class: 'menu-item-label' }, option.label), selected ? icon('check', 14) : h('span', { class: 'sort-menu-check-spacer', 'aria-hidden': 'true' }));
        control.addEventListener('click', () => {
            ctx.ui.librarySort = option.value;
            sort.open = false;
            ctx.render();
        });
        sortPopover.append(control);
    }
    sort.addEventListener('keydown', (event) => {
        if (event.key === 'Escape' && sort.open) {
            event.preventDefault();
            sort.open = false;
            sortSummary.focus({ preventScroll: true });
        }
    });
    sort.append(sortSummary, sortPopover);
    // On a live install the page's "All" is first the files and folders the
    // agent gave, and the header's Select chooses those.
    const port = ctx.state.mode === 'live' && filter === 'all' ? ctx.agentFiles : undefined;
    // Choosing the agent's files ends where they aren't shown.
    if (ctx.state.mode === 'live' && port === undefined && ctx.agentFiles !== undefined)
        endChoosing(ctx, ctx.agentFiles);
    const given = port === undefined ? [] : liveLibraryActions(ctx, port);
    const title = port === undefined ? libraryNames[filter] : 'Library';
    const page = h('div', { class: 'page wide-page library-page' }, h('header', { class: 'page-header' }, h('h1', {}, title), h('div', { class: 'page-actions' }, ctx.state.mode === 'live' && items.length < 2 ? null : sort, ...given, ctx.state.mode === 'live' ? null : button(ctx.ui.selectionMode ? 'Done' : 'Select', () => { ctx.ui.selectionMode = !ctx.ui.selectionMode; ctx.ui.selectedArtifacts.clear(); ctx.render(); }), layoutButton(ctx), ctx.state.mode === 'live' ? null : button('Create an artifact', () => ctx.createArtifact(), { icon: 'plus', variant: 'primary' }))));
    if (appendContentState(ctx, page, 'library'))
        return page;
    if (ctx.state.mode === 'live')
        page.append(...[connectionNote(ctx, ctx.agentFiles === undefined || ctx.agentFiles.current().kind === 'read'), searchNote(ctx)].filter(note => note !== null));
    if (port !== undefined) {
        page.append(h('section', { class: 'given-library', 'aria-label': 'Files and folders the agent gave you' }, ...liveLibrary(ctx, port)));
        // What the build store keeps follows, only when it keeps something.
        if (items.length === 0)
            return page;
    }
    // Documents and Images are first those the agent gave, by the names they carry.
    const kind = ctx.state.mode === 'live' && (filter === 'documents' || filter === 'images') ? filter : undefined;
    if (kind !== undefined && ctx.agentFiles !== undefined) {
        const named = liveLibraryOf(ctx, ctx.agentFiles, kind);
        if (named.length > 0)
            page.append(h('section', { class: 'given-library', 'aria-label': `${libraryNames[kind]} the agent gave you` }, ...named));
        // What isn't read yet isn't said to be missing.
        if ((named.length > 0 || ctx.agentFiles.current().kind !== 'read') && !items.length)
            return page;
    }
    if (ctx.ui.selectionMode && ctx.state.mode !== 'live')
        page.append(h('div', { class: 'selection-bar' }, `${ctx.ui.selectedArtifacts.size} selected`, button(filter === 'trash' ? 'Restore selected' : 'Move selected to Trash', () => {
            const ids = [...ctx.ui.selectedArtifacts];
            ctx.dialogs.confirm(filter === 'trash' ? 'Restore selected artifacts?' : 'Move selected artifacts to Trash?', filter === 'trash' ? 'The selected files will return to your library.' : 'These files can be restored for 30 days. Published snapshots are not changed.', () => {
                void (async () => {
                    for (const id of ids)
                        await ctx.run({ type: filter === 'trash' ? 'artifact.restore' : 'artifact.trash', id }, true);
                    ctx.ui.selectedArtifacts.clear();
                    ctx.render();
                })();
            }, { label: filter === 'trash' ? 'Restore' : 'Move to Trash', danger: filter !== 'trash' });
        }, { variant: filter === 'trash' ? 'primary' : 'danger', disabled: ctx.ui.selectedArtifacts.size === 0 })));
    if (items.length > 0 || ctx.state.mode !== 'live')
        page.append(h('div', { class: 'section-heading library-section-label' }, h('h2', {}, filter === 'trash' ? 'Recoverable for 30 days' : libraryNames[filter]), h('span', { class: 'muted tiny' }, `${items.length} ${items.length === 1 ? 'item' : 'items'}${ctx.state.mode === 'live' ? '' : ' · sample workspace'}`)));
    if (!items.length && ctx.state.mode === 'live') {
        // Builds don't reach the app yet (#1383): what the agent gave is on the page's "All", whatever its kind.
        const searching = ctx.ui.navSearch.trim() !== '';
        const [ones, one] = kind === 'images' ? ['Pictures', 'a picture'] : ['Documents', 'a document'];
        // A name says what a file is, or doesn't: those it doesn't may be what's looked for.
        const others = searching || ctx.agentFiles === undefined ? 0 : unsorted(ctx.agentFiles);
        const empty = emptyState(searching ? 'search' : 'library', searching ? 'No file here matches your search.' : others > 0 ? `Nothing here is named as ${one}.` : `No ${ones.toLowerCase()} here.`, others > 0 ? others === 1 ? '1 other item, whose name doesn’t say what it is, is in All artifacts.' : `${others} other items, whose names don’t say what they are, are in All artifacts.` : `${ones} the agent gives you in the chat show here. Everything it gave you is in All artifacts.`);
        const all = button('Go to All artifacts', () => ctx.navigate('library', 'all'), { variant: 'ghost' });
        all.setAttribute('data-focus-next', 'main');
        empty.append(all);
        page.append(empty);
    }
    else if (!items.length)
        page.append(emptyState(filter === 'trash' ? 'trash' : 'library', 'Nothing here yet.', 'Create an artifact using the button above.'));
    else
        page.append(h('div', { class: ctx.ui.libraryLayout === 'grid' ? 'artifact-grid' : 'artifact-list' }, ...items.map((item) => artifactCard(ctx, item))));
    return page;
}
function artifactCard(ctx: AppContext, item: DeepReadonly<Artifact>): HTMLElement {
    // On a live install Select chooses the agent's files, never these.
    const selecting = ctx.ui.selectionMode && ctx.state.mode !== 'live';
    const open = (): void => {
        if (selecting) {
            if (ctx.ui.selectedArtifacts.has(item.id))
                ctx.ui.selectedArtifacts.delete(item.id);
            else
                ctx.ui.selectedArtifacts.add(item.id);
            ctx.render();
        }
        else
            ctx.openArtifact(item.id);
    };
    const preview: HTMLElement[] = [];
    if (item.format === 'image' && item.asset)
        preview.push(loadingImage({ src: item.asset, alt: item.title, lazy: true, fit: 'contain', className: 'thumbnail-loading-image' }));
    else if (item.format === 'slides')
        preview.push(h('div', { class: 'slide-thumbnail' }, h('span', {}, 'A WEEKEND, WELL SPENT'), h('strong', {}, item.slides[0]?.[0]?.text ?? item.title), h('small', {}, `${item.slides.length} editable slides`)));
    else if (item.format === 'video')
        preview.push(h('div', { class: 'video-thumb' }, loadingImage({ src: item.id === 'video' ? './media/video-poster.png' : './media/hatchling-avatar.png', alt: '', lazy: true, className: 'thumbnail-loading-image' }), icon('play', 32)));
    else if (item.format === 'audio')
        preview.push(h('div', { class: 'audio-thumb' }, icon('audio', 48), h('span', {}, 'A small pause')));
    else if (item.format === 'app')
        preview.push(h('div', { class: 'app-thumbnail' }, h('span', { class: 'eyebrow' }, 'A LITTLE LESS TO CARRY'), h('strong', {}, 'The packing list'), ...item.content.split('\n').slice(0, 3).map((line) => h('span', {}, icon('goal', 13), line))));
    else
        preview.push(h('div', { class: 'document-thumbnail' }, markdown(item.content, true, { links: ctx.state.mode === 'scripted' })));
    const sub = `${item.format === 'markdown' ? 'Text' : item.kind === 'document' ? 'Document' : item.kind === 'page' ? 'Live page' : item.kind === 'app' ? 'Interactive app' : item.format} · ${item.pinned ? 'Pinned' : 'No recent activity'}`;
    const actions: CardParts['actions'] = item.trashUntil ? [
        { label: 'Restore', icon: 'refresh', action: () => { void ctx.run({ type: 'artifact.restore', id: item.id }); } },
    ] : [
        ...(ctx.state.mode === 'live' ? [] : [{ label: item.pinned ? 'Unpin' : 'Pin', icon: 'pin' as const, action: () => { void ctx.run({ type: 'artifact.pin', id: item.id }); } }]),
        { label: 'Share', icon: 'share', action: () => openShare(ctx, item.id) },
        { label: item.kind === 'page' || item.kind === 'app' ? 'Open live artifact' : 'Download', icon: item.kind === 'page' || item.kind === 'app' ? 'globe' : 'download', action: () => {
                if (item.kind === 'page' || item.kind === 'app')
                    ctx.openArtifact(item.id);
                else
                    void ctx.run({ type: 'artifact.download', id: item.id });
            } },
        ...(ctx.state.mode === 'live' ? [] : [{ label: 'Move to Trash', icon: 'trash' as const, danger: true, action: () => ctx.dialogs.confirm('Move to Trash?', 'You can restore this artifact for 30 days. Published snapshots stay unchanged.', () => { void ctx.run({ type: 'artifact.trash', id: item.id }); }, { label: 'Move to Trash', danger: true }) }]),
    ];
    return libraryCard({ title: item.title, sub, preview, previewClass: `preview-${item.format}`, typeIcon: artifactIcon(item.format), typeClass: item.format, openLabel: `Open ${item.title}`, menuLabel: `Actions for ${item.title}`, actions, selecting, selected: selecting && ctx.ui.selectedArtifacts.has(item.id), onOpen: open, attributes: { 'data-artifact': item.id, 'data-motion': `artifact-${item.id}` } });
}
export function openShare(ctx: AppContext, id: string): void {
    const item = ctx.state.artifacts.find((entry) => entry.id === id);
    if (!item)
        return;
    if (item.kind === 'media') {
        ctx.dialogs.open('Share a media copy', h('div', { class: 'stack' }, h('p', {}, ctx.state.mode === 'live' ? 'Download this media to share a copy.' : 'Download this media to share a local copy. Public media hosting is not provided by the scripted adapter.'), button('Download media', () => { void ctx.run({ type: 'artifact.download', id: item.id }); }, { icon: 'download', variant: 'primary' })));
        return;
    }
    if (!canPublish(item.kind)) {
        ctx.dialogs.open('This app stays private', h('div', { class: 'stack' }, icon('lock', 32), h('p', {}, 'Interactive apps cannot be published. Their application data never leaves their host-side workspace.'), h('p', { class: 'muted' }, 'Chat artifact links are not share links.')));
        return;
    }
    const content = h('div', { class: 'stack' }, h('div', { class: 'share-artifact' }, icon(artifactIcon(item.format), 28), h('strong', {}, item.title), pill(`Version ${item.version}`)), h('p', {}, item.publishedVersion ? 'An existing snapshot is unchanged. Updating it needs a fresh approval for this exact version.' : ctx.state.mode === 'live' ? 'Sharing needs your approval of this exact version, so review it first. Later edits don’t change what’s shared.' : 'Publishing makes a static copy visible to anyone with its public link. Review the content before approving.'), ctx.state.mode === 'live' ? null : h('div', { class: 'notice' }, icon('shield', 18), 'This frontend only creates a local preview link. No content is publicly hosted or uploaded.'));
    const ref = ctx.dialogs.open('Share an approved snapshot', content);
    const approve = button(item.publishedVersion ? 'Approve updated snapshot' : 'Approve snapshot', () => {
        void ctx.run({ type: 'artifact.publish', id: item.id, approvedVersion: item.version }).then((result) => {
            if (result.ok && ctx.state.mode === 'live')
                ref.close();
            if (!result.ok || !result.id)
                return;
            const link = `${location.href.split('#')[0] ?? ''}#published/${result.id}`;
            const input = h('input', { readonly: true, value: link, 'aria-label': 'Local snapshot preview link' });
            content.replaceChildren(h('div', { class: 'notice good-notice' }, icon('check', 20), 'Approved local snapshot. No public upload occurred.'), h('label', { class: 'form-field' }, 'Local preview link', input), button('Copy preview link', () => { void navigator.clipboard.writeText(link).then(() => ctx.toast('Local preview link copied.')).catch(() => { input.select(); ctx.toast('Select and copy the preview link.'); }); }, { icon: 'copy' }), button('Open approved snapshot', () => { ref.close(); ctx.navigate('published', result.id); }, { variant: 'primary' }));
        });
    }, { variant: 'primary', icon: 'share' });
    content.append(approve);
}
export function createArtifactDialog(ctx: AppContext, format: ArtifactFormat = 'markdown'): void {
    const form = h('form', { class: 'stack' }, field('Artifact title', 'title', '', { placeholder: 'A useful next step', required: true, autofocus: true }), selectField('Format', 'format', [{ value: 'markdown', label: 'Markdown document · editable' }, { value: 'slides', label: 'Slide deck · editable layers' }, { value: 'csv', label: 'CSV · downloadable table' }, { value: 'html', label: 'Static page · live preview' }, { value: 'app', label: 'Interactive app · never publishable' }], format), h('p', { class: 'muted text-small' }, 'The scripted adapter creates finished sample content. A live adapter can replace creation without changing this screen.'));
    const submit = h('button', { class: 'button primary', type: 'submit' }, icon('plus', 16), 'Create artifact');
    form.append(submit);
    const ref = ctx.dialogs.open('Create an artifact', form);
    form.addEventListener('submit', (event) => {
        event.preventDefault();
        const chosen = valueOf(form, 'format');
        if (!isFormat(chosen))
            return;
        void ctx.run({ type: 'artifact.create', title: valueOf(form, 'title'), format: chosen }).then((result) => {
            if (result.ok && result.id) {
                ref.close();
                ctx.openArtifact(result.id);
            }
        });
    });
}
