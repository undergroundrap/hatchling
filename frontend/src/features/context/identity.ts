import type { AppContext } from '../../app/context.js';
import { h } from '../../components/dom.js';
import { coverHeart } from '../../components/pictograms.js';
import { button } from '../../components/ui.js';
import type { MemoryDetailsPort } from '../../session/memory.js';
import { coverArt } from './cover-art.js';
import type { CoverKind } from './cover-art.js';
import { openMemoryFile } from '../library/memory-viewer.js';
/** Identity is a first-class Markdown document, not a profile form. */
export function editIdentity(ctx: AppContext): void {
    ctx.dialogs.closeAll();
    ctx.openMemoryDocument('identity-profile');
}
/** What the MEMORY file is made of, as last read: another once one of its memories is. Null until they've been read. */
function keptVersion(ctx: AppContext, port: MemoryDetailsPort): string | null {
    // Only the owner's are in the file: the agent's notes of its own work aren't.
    return port.listed() === 'read' ? JSON.stringify(ctx.state.memory.filter((entry) => entry.id.startsWith('user/')).map((entry) => [entry.id, entry.body, port.of(entry.id)?.kind ?? null])) : null;
}
/** A document's cover, its file being `version` now: light crosses it once that's another. */
function cover(ctx: AppContext, kind: CoverKind, title: string, date: string, version: string | null, open: () => void): HTMLElement {
    const control = h('button', { class: `identity-cover cover-${kind}`, type: 'button', 'aria-label': `Open ${title}`, 'aria-description': `Access with care. ${date}` }, coverArt(ctx, kind, version), h('span', { class: 'cover-heading' }, h('strong', {}, title), h('span', {}, 'ACCESS WITH CARE')), h('span', { class: 'cover-footer' }, h('time', {}, date), coverHeart()));
    control.addEventListener('click', open);
    return control;
}
export function renderIdentity(ctx: AppContext): HTMLElement {
    const card = h('section', { class: 'identity-card', 'aria-label': 'Agent identity' }, h('div', { class: 'identity-heading' }, h('div', { class: 'identity-description' }, h('h3', {}, ctx.state.settings.name), h('p', { title: ctx.state.settings.vibe }, ctx.state.settings.vibe)), h('span', { class: 'identity-badge', 'aria-hidden': 'true' }, h('img', { src: './media/identity-badge.png', alt: '' }))), ctx.state.settings.vibe ? h('div', { class: 'identity-vibe' }, h('h4', {}, 'VIBE'), h('p', {}, ctx.state.settings.vibe)) : null, ctx.state.mode === 'live' ? null : button('Edit', () => editIdentity(ctx), { icon: 'edit', className: 'identity-edit' }));
    const covers = h('div', { class: 'identity-covers' });
    const port = ctx.state.mode === 'live' ? ctx.memoryDetails : undefined;
    if (port) {
        // Connected (WO-059): the owner's memory, read from Hatchling when opened.
        covers.append(cover(ctx, 'memory', 'MEMORY', port.newest() ?? '', keptVersion(ctx, port), () => { void openMemoryFile(ctx); }));
        return h('div', { class: 'identity-panel' }, card, covers);
    }
    for (const kind of ['soul', 'memory'] as const) {
        const entry = ctx.state.memory.find((item) => item.id === `identity-${kind}`);
        if (entry)
            covers.append(cover(ctx, kind, entry.title, entry.date, entry.body, () => ctx.openMemoryDocument(entry.id)));
    }
    return h('div', { class: 'identity-panel' }, card, covers);
}
