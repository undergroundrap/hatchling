import { h } from '../../components/dom.js';
import { button, markdown, menu } from '../../components/ui.js';
import { broughtUp, bulletIds, readable, saveSaid, unreadableSaid } from '../../session/memory.js';
import type { BroughtUp, MemoryDetailsPort, MemorySave } from '../../session/memory.js';
import { MOST_MEMORY_FILE, overBy } from '../../session/limits.js';
import { identityDocumentId } from '../../presentation/format.js';
import type { AppContext } from '../../app/context.js';
import { createMarkdownEditor } from './markdown-editor.js';
import type { GoesOn } from './markdown-editor.js';
import { revealedRun, revealedText } from '../approvals/fields.js';
/** What the MEMORY file says of itself, `over` being how much too long it is to be saved: not part of the file. */
const memoryAbout = (over: string | null): string => `${over === null ? '' : `**This file is about ${over} too long to be saved.** You can edit it here, but Save works only once it’s that much shorter. Shorten or remove memories here, or forget some on the Memory page.\n\n`}**About this file.** This is your memory: what Hatchling keeps about you and gives the agent, by kind. Under each memory is where it came from.\n\n${over === null ? 'You can change it here at any time: edit' : 'To change it here, edit'}, add, move or remove memories, and Save says what will change first. The agent can’t edit this file. It can ask to keep or forget something, and the memory loop tidies what’s kept: the Memory page says what waits for you and whether memory is automatic. While editing, each memory ends with a note in \`<!-- -->\` that says which it is: leave it as it is.\n\nThis note is not part of the file.`;
/** What it says of itself when it's too long to come as one document (#1602). */
const READ_ONLY_ABOUT = '**This file is read-only, because it’s too long to change as one file.** You can read it here and download it. On the Memory page you can forget what you don’t need: once the file is short enough, you can change it here again.\n\n**About this file.** This is your memory: what Hatchling keeps about you and gives the agent, by kind. Under each memory is where it came from.\n\nThis note is not part of the file.';
/** What a save that found the memories changed says. */
const CHANGED_SINCE = 'Your memory changed since you started this edit, so nothing was saved this time. It’s shown as it is now: check it, then save your edit again.';
/** The same, once they said yes: it may have changed, or a change couldn't be written after others were. */
const NOT_ALL = 'Not all of your edit was saved: your memory changed meanwhile, or a change couldn’t be written. It’s shown as it is now: check it, then save your edit again.';
/** Asks the owner `title`, saying `body`: whether they chose `label`. */
function asked(ctx: AppContext, title: string, body: string, label: string, danger: boolean): Promise<boolean> {
    return new Promise((resolve) => { ctx.dialogs.confirm(title, body, () => resolve(true), { label, danger, cancelled: () => resolve(false) }); });
}
/** The memory as it's read. A file that's only read is given no more: it has no way to save. */
export type MemoryReader = Omit<MemoryDetailsPort, 'saveDocument'>;
/** Under each memory in the file `text`, where it came from, as the Memory page says it. */
function origins(port: MemoryReader, text: string): (index: number) => Node | null {
    const ids = bulletIds(text);
    return (index) => {
        const id = ids[index];
        return id ? h('span', { class: 'memory-origin' }, port.of(id)?.origin ?? 'Hatchling couldn’t read where this came from') : null;
    };
}
/** Reads what's kept again when the file `text` has a memory the app wasn't told of, as background work keeps them too, or lacks one it lists: it may be one that can't be read now. */
async function readOrigins(ctx: AppContext, port: MemoryReader, text: string): Promise<void> {
    const ids = bulletIds(text);
    if (ids.some((id) => id !== null && port.of(id) === undefined) || ctx.state.memory.some(({ id }) => id.startsWith('user/') && !ids.includes(id)))
        await port.retry();
}
/** How many of what's kept the file leaves out because they can't be read. */
const unreadable = (port: MemoryDetailsPort): number => port.unreadable?.() ?? 0;
/** What the file `text` says of itself, and that some of what's kept can't be in it. */
function about(port: MemoryDetailsPort, text: string): string {
    const said = unreadableSaid(unreadable(port));
    const itself = memoryAbout(overBy(text, MOST_MEMORY_FILE));
    return said === null ? itself : `**${said}** Saving the file changes nothing about ${unreadable(port) === 1 ? 'it' : 'them'}.\n\n${itself}`;
}
/**
 * Saves the edit `from`, as the owner confirms (WO-059 slice 2): what it
 * would do first, then a confirmation, and its own for forgetting. Whether it
 * was saved, or the edit brought up to what's kept now, when that had changed;
 * `seen` is told the file as it is now.
 */
async function saveFile(ctx: AppContext, port: MemoryDetailsPort, from: GoesOn, seen: (version: string, text: string) => void): Promise<boolean | GoesOn> {
    const { content: text, version } = from;
    const preview = await port.saveDocument(text, version, false);
    if (preview.kind !== 'would')
        return said(ctx, port, from, preview, seen);
    if (preview.kept + preview.changed + preview.forgotten === 0) {
        ctx.toast('Nothing to change.');
        return true;
    }
    if (!await asked(ctx, 'Save your memory?', `${saveSaid(preview)}. If a change can’t be written, Hatchling says so, and shows your memory as it is then.`, 'Save', false))
        return false;
    const many = preview.forgotten === 1 ? '1 memory' : `${preview.forgotten} memories`;
    if (preview.forgotten > 0 && !await asked(ctx, `Forget ${many}?`, `The agent won’t be given ${preview.forgotten === 1 ? 'it' : 'them'} any more, and Hatchling won’t ask to keep the same words again. Your messages that say all of ${preview.forgotten === 1 ? 'it' : 'one of them'} are deleted for good. This can’t be undone.`, `Forget ${many}`, true))
        return false;
    const saved = await port.saveDocument(text, version, true);
    if (saved.kind !== 'saved')
        return said(ctx, port, from, saved, seen, NOT_ALL);
    await readOrigins(ctx, port, saved.text);
    seen(saved.version, saved.text);
    ctx.toast(`Saved: ${saveSaid(saved).toLowerCase()}.${saved.messages === undefined ? '' : ` ${saved.messages}`}`);
    return true;
}
/** What a save that wasn't applied, or not all of it, says: `since`, when the memories aren't what it was made from. Never saved. */
async function said(ctx: AppContext, port: MemoryDetailsPort, from: GoesOn, save: MemorySave, seen: (version: string, text: string) => void, since = CHANGED_SINCE): Promise<false | GoesOn> {
    switch (save.kind) {
        case 'would':
        case 'saved':
            ctx.toast('Hatchling answered with something else, so nothing is confirmed. Open MEMORY again to check.', true);
            return false;
        case 'changed_since': {
            await readOrigins(ctx, port, save.text);
            seen(save.version, save.text);
            const up = broughtUp(from.content, from.original, save.text);
            openNow(ctx, port, save.text, up);
            ctx.toast(since, true);
            return { content: up.text, original: save.text, version: save.version };
        }
        case 'not_saved':
            // The reason can quote the owner's line: its hidden characters show.
            ctx.toast(save.bullet > 0 ? `Not saved. Bullet ${save.bullet}: ${revealedText(save.reason)}.` : `Not saved: ${revealedText(save.reason)}.`, true);
            return false;
        case 'failed':
            ctx.toast(save.message, true);
            return false;
    }
}
/**
 * The MEMORY file as it is now, over an edit made from an older one: only
 * read, in a dialog, so the edit stays open in its dock beneath it. First
 * what `up` put in that edit, took out of it, and left in it all the same.
 */
function openNow(ctx: AppContext, port: MemoryDetailsPort, text: string, { came, gone, stays }: BroughtUp): void {
    const [more, less, still] = [bulletIds(came).length, bulletIds(gone).length, bulletIds(stays).length];
    const changed = [
        ...more === 0 ? [] : [more === 1 ? '**1 memory is new, or changed, since you started this edit.** It’s at the end of your edit now. Saving keeps it, unless you take it out there.' : `**${more} memories are new, or changed, since you started this edit.** They’re at the end of your edit now. Saving keeps them, unless you take them out there.`, came],
        ...less === 0 ? [] : [less === 1 ? '**1 memory isn’t in the file any more.** It’s taken out of your edit too.' : `**${less} memories aren’t in the file any more.** They’re taken out of your edit too.`, gone],
        ...still === 0 ? [] : [still === 1 ? '**1 memory you changed or moved here was forgotten or corrected elsewhere.** It’s still in your edit: take it out there, unless you want it kept as new.' : `**${still} memories you changed or moved here were forgotten or corrected elsewhere.** They’re still in your edit: take them out there, unless you want them kept as new.`, stays],
    ].join('\n\n');
    ctx.dialogs.open('MEMORY.md, as it is now', h('div', { class: 'memory-file-now' }, changed === '' ? null : h('aside', { class: 'document-about' }, markdown(readable(changed), true, { reveal: revealedRun, underBullet: (at) => at < more ? origins(port, came)(at) : null })), markdown(readable(text, unreadable(port)), true, { reveal: revealedRun, underBullet: origins(port, text) })), 'memory-file-now-dialog');
}
/** Why the MEMORY file can't be read to be changed, when it can't. One that's too long still opens, read-only. */
export const UNREAD = { off: 'Hatchling keeps no memory on this install: its configuration doesn’t give it a place (HATCHLING_MEMORY_DIR).', failed: 'Hatchling couldn’t read your memory just now. Try again in a moment.', unread: 'Hatchling hasn’t read your memory yet.', too_long: 'Your MEMORY file is too long to add to or change. Forget something you don’t need on the Memory page first.' } as const;
/** The dock the MEMORY file is in, over the whole page. */
function fileDock(ctx: AppContext, root: HTMLElement): ReturnType<AppContext['dock']['open']> {
    return ctx.dock.open('MEMORY.md', root, 'memory-dock memory-file-dock', undefined, { expanded: true, preserveRail: true });
}
/** Downloads the file `text`, without its references, `missing` of what's kept being left out of it. */
function download(ctx: AppContext, text: string, missing: number): void {
    void ctx.run({ type: 'support.download', title: 'MEMORY', body: readable(text, missing) });
}
/**
 * The MEMORY file when it's too long to come as one document (#1602): made from
 * the list, page by page, only to read and download. Until every page is read,
 * it says so, and nothing of it is shown.
 */
async function openReadOnly(ctx: AppContext, port: MemoryReader): Promise<void> {
    const said = h('p', { class: 'muted', role: 'status' });
    const column = h('div', { class: 'editor-reading-column' }, said);
    const ref = fileDock(ctx, h('div', { class: 'document-workspace' }, column));
    const read = async (): Promise<void> => {
        said.textContent = 'Reading your memory. It’s long, so this can take a moment.';
        column.replaceChildren(said);
        const all = await port.readAll();
        if (all.kind !== 'read_only') {
            said.textContent = all.kind === 'off' ? UNREAD.off : 'Hatchling couldn’t read all of your memory just now, so none of it is shown here. Try again in a moment.';
            if (all.kind === 'failed')
                column.append(button('Try again', () => {
                    // The button goes, and the keyboard with it.
                    ref.element.querySelector<HTMLElement>('h2')?.focus({ preventScroll: true });
                    void read();
                }, { variant: 'secondary' }));
            return;
        }
        await readOrigins(ctx, port, all.text);
        const lost = unreadableSaid(all.unreadable);
        column.replaceChildren(h('aside', { class: 'document-about' }, markdown(lost === null ? READ_ONLY_ABOUT : `**${lost}**\n\n${READ_ONLY_ABOUT}`)), markdown(readable(all.text, all.unreadable), true, { reveal: revealedRun, underBullet: origins(port, all.text) }));
        ref.element.querySelector('.dock-header-actions')?.prepend(menu('Document options', [{ label: 'Download Markdown', icon: 'download', action: () => download(ctx, all.text, all.unreadable) }]));
    };
    await read();
}
/**
 * The owner's memory as one file (WO-059), read from Hatchling each time
 * it's opened: to read, edit and save, and download. It opens over the whole
 * page; the dock's own control puts it beside the chat.
 */
export async function openMemoryFile(ctx: AppContext): Promise<void> {
    const port = ctx.memoryDetails;
    if (!port)
        return;
    const read = await port.readDocument();
    if (read.kind === 'too_long')
        return openReadOnly(ctx, port);
    if (read.kind !== 'read') {
        ctx.toast(UNREAD[read.kind], true);
        return;
    }
    await readOrigins(ctx, port, read.text);
    // The file as it is now, as far as it's been read: a save moves it. An unsaved edit has its own.
    let now = { version: read.version, text: read.text };
    const seen = (version: string, text: string): void => { now = { version, text }; };
    const editor = createMarkdownEditor(ctx, {
        // One key for the file: an unsaved edit is there again when it's reopened.
        key: 'memory-file', label: 'MEMORY', shown: text => readable(text, unreadable(port)), reread: true, reveal: revealedRun,
        underBullets: (text) => origins(port, text),
        content: () => now.text,
        version: () => now.version,
        // Asked each time it's drawn: once saved, it may not be too long any more.
        get about() { return about(port, now.text); },
        // With no version, it's made from none: never from the one that's there now.
        save: (content, original, version = '') => saveFile(ctx, port, { content, original, version }, seen),
    });
    const ref = fileDock(ctx, editor.root);
    ref.element.querySelector('.dock-header-actions')?.before(editor.toolbar);
    const actions = ref.element.querySelector('.dock-header-actions');
    actions?.prepend(menu('Document options', [
        { label: 'Edit document', icon: 'edit', action: editor.edit },
        { label: 'Download Markdown', icon: 'download', action: () => download(ctx, now.text, unreadable(port)) },
    ]));
}
export function openMemoryViewer(ctx: AppContext, id: string): void {
    const entry = ctx.state.memory.find((note) => note.id === id);
    if (!entry) {
        ctx.toast('This note is no longer available.', true);
        return;
    }
    const title = entry.title.endsWith('.md') ? entry.title : `${entry.title}.md`;
    const editor = createMarkdownEditor(ctx, {
        // The agent writes these too: their hidden characters show.
        key: `memory:${id}`, label: entry.title, compactToolbar: id === identityDocumentId, reveal: revealedRun,
        content: () => ctx.state.memory.find((note) => note.id === id)?.body ?? entry.body,
        about: id === identityDocumentId ? '**About this file.** This is how hatchling describes itself. It records the name you gave hatchling, its character, and how it comes across. hatchling reads it at the start of each conversation so it stays consistent, and updates it when the two of you change these things together. You can edit it at any time. This note is not part of the file.' : id === 'identity-soul' ? '**About this file.** This is hatchling’s persona. It sets out the values and habits hatchling tries to hold to in every conversation. It starts from a template that ships with hatchling. hatchling may refine it over time and tells you when it does. You can edit it at any time. This notice is not part of the file.' : '**About this file.** Your editable local memory notes. Keep passwords, verification codes, tokens, and payment details out of this document. This notice is not part of the file.',
        save: async (body, original) => (await ctx.run({ type: 'memory.save', id, title: entry.title, body, expectedBody: original }, true)).ok,
    });
    const ref = ctx.dock.open(title, editor.root, `memory-dock ${id === identityDocumentId ? 'identity-document-dock' : ''}`, undefined, id === identityDocumentId ? { expanded: true, preserveRail: true } : {});
    ref.element.querySelector('.dock-header-actions')?.before(editor.toolbar);
    if (id === identityDocumentId) {
        const actions = ref.element.querySelector('.dock-header-actions');
        const expand = actions?.querySelector<HTMLButtonElement>('button');
        const options = menu('Document options', [
            { label: 'Edit document', icon: 'edit', action: editor.edit },
            { label: 'Download Markdown', icon: 'download', action: () => { void ctx.run({ type: 'support.download', title: 'IDENTITY', body: ctx.state.memory.find(note => note.id === id)?.body ?? entry.body }); } },
            { label: 'Switch split / full view', icon: 'expand', action: () => expand?.click() },
        ]);
        expand?.remove();
        actions?.prepend(options);
    }
}
