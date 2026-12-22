// Bringing memories in on a real install (#526): the owner's own words, typed
// or from a text file, each line one memory, and a MEMORY file's as it has them. They're saved as an edit of the
// MEMORY file is (WO-059): the broker says first what it would do, and what's
// added is only ever added. A file can't change or forget what's kept.
import type { AppContext } from '../../app/context.js';
import type { MemoryDetailsPort, MemorySave } from '../../session/memory.js';
import { h, valueOf } from '../../components/dom.js';
import { selectField, textareaField } from '../../components/ui.js';
import { documentBullets, NOTHING_KEPT } from '../../session/memory.js';
import { revealedText } from '../approvals/fields.js';
import { UNREAD } from '../library/memory-viewer.js';
/** The most a MEMORY file saved to Hatchling holds, in bytes. */
const MOST = 48 * 1024;
/** The kinds a memory is kept under, by the MEMORY file's own headings. */
const KINDS = ['About you', 'How you want it to work', 'About your work', 'Where something is'] as const;
type Kind = typeof KINDS[number];
/** A memory found in a text: its whole words, and the kind its heading names, null under none. */
export interface FoundMemory {
    readonly kind: Kind | null;
    readonly words: string;
}
/** The memories to add under a kind. */
export interface ImportGroup {
    readonly kind: Kind;
    readonly memories: readonly string[];
}
/** `text` without its comments, each from the last `<!--` before a `-->`: one that's never closed is words, and so is what's after it. */
function withoutComments(text: string): string {
    const parts = text.split('-->');
    const last = parts.pop() ?? '';
    return parts.map(part => part.includes('<!--') ? part.slice(0, part.lastIndexOf('<!--')) : `${part}-->`).join('') + last;
}
/** How far in the first word of `line` is, in columns: a tab goes on to the next fourth. */
function indented(line: string): number {
    let columns = 0;
    for (const space of /^[ \t]*/u.exec(line)?.[0] ?? '')
        columns += space === '\t' ? 4 - columns % 4 : 1;
    return columns;
}
/** `line` without as much of its indent as its bullet's words are in. */
function outdented(line: string, columns: number): string {
    let from = 0;
    while (from < line.length && indented(line.slice(0, from)) < columns && /[ \t]/u.test(line.charAt(from)))
        from++;
    return line.slice(from);
}
/** The number `line` starts with, as an item of a numbered list does. */
function numbered(line: string): number | null {
    const number = /^\s*(\d{1,3})[.)]\s/u.exec(line)?.[1];
    return number === undefined ? null : Number(number);
}
/** Whether an item numbered 2 comes after `lines[at]`, past what's indented under it. */
function secondFollows(lines: readonly string[], at: number): boolean {
    const under = indented(lines[at] ?? '') + 2;
    const next = lines.slice(at + 1).find(line => line.trim() !== '' && indented(line) < under);
    return next !== undefined && numbered(next) === 2;
}
/**
 * The memories in `text`. Each line is one, without its bullet, or its
 * number where it's in a list that counts from 1. What's indented under a
 * bullet or a number is more of that memory, lines, paragraphs and bullets of
 * its own, as the MEMORY file writes one: that file comes back whole, each
 * memory under its own heading. Headings, rules and empty lines are none. Nor
 * is what's in a comment: that's how the file names a memory that's kept, and
 * an import names none.
 */
export function importedMemories(text: string): FoundMemory[] {
    const found = new Map<string, FoundMemory>();
    const keep = (kind: Kind | null, said: string): void => {
        const words = said.trim();
        if (words !== '' && !found.has(words))
            found.set(words, { kind, words });
    };
    const lines = withoutComments(text.replaceAll('\r\n', '\n')).split('\n');
    let kind: Kind | null = null;
    /** How deep the heading that gave `kind` is: one below it is within it. */
    let level = 0;
    /** The bullet or number being read: where it starts, where its words do, and its lines. */
    let open: {
        readonly at: number;
        readonly inner: number;
        readonly said: string[];
    } | null = null;
    /** The number that goes on with the list being read. */
    let next: number | null = null;
    for (const [place, line] of lines.entries()) {
        const words = line.trim();
        if (open !== null && (words === '' || indented(line) >= open.at + 2)) {
            open.said.push(outdented(line, open.inner));
            continue;
        }
        if (open !== null)
            keep(kind, open.said.join('\n'));
        open = null;
        if (words === '')
            continue;
        const at = indented(line);
        const number = numbered(line);
        if (number !== null && (number === next || (number === 1 && secondFollows(lines, place)))) {
            const said = line.trimStart().replace(/^\d+[.)]\s+/u, '');
            open = { at, inner: at + line.trimStart().length - said.length, said: [said] };
            next = number + 1;
            continue;
        }
        next = null;
        const heading = /^(#{1,6})(?:\s+(.*))?$/u.exec(words);
        if (heading !== null) {
            const depth = heading[1]?.length ?? 0;
            const named = KINDS.find(each => each === heading[2]);
            if (named !== undefined || depth <= level) {
                kind = named ?? null;
                level = named === undefined ? 0 : depth;
            }
            continue;
        }
        if (/^([-*_])(?:\s*\1){2,}$/u.test(words))
            continue;
        if (/^[-*•+](?:\s|$)/u.test(words))
            open = { at, inner: at + 2, said: [line.trimStart().slice(1)] };
        else if (words !== NOTHING_KEPT)
            keep(kind, words);
    }
    if (open !== null)
        keep(kind, open.said.join('\n'));
    return [...found.values()];
}
/** The MEMORY file `text` with `groups` added at its end, each under its kind, a memory's later lines indented as the file's are. */
export function withImported(text: string, groups: readonly ImportGroup[]): string {
    const added = groups.map(group => `\n\n## ${group.kind}\n\n${group.memories.map(memory => `- ${memory.replaceAll('\n', '\n  ')}`).join('\n')}`);
    return `${text.trimEnd()}${added.join('')}\n`;
}
function counted(memories: number): string {
    return memories === 1 ? '1 memory' : `${memories} memories`;
}
/** Everything a yes is said to: each memory whole under the kind it's kept under, then those left out as kept already. */
function review(groups: readonly ImportGroup[], leftOut: readonly string[]): HTMLElement {
    const list = (title: string, memories: readonly string[]): readonly HTMLElement[] => [h('h3', {}, title), h('ul', {}, ...memories.map(memory => h('li', {}, revealedText(memory))))];
    return h('div', { class: 'import-review', role: 'region', 'aria-label': 'What you’re adding', tabindex: 0 }, ...groups.flatMap(group => list(`Under “${group.kind}”`, group.memories)), ...(leftOut.length === 0 ? [] : list('Kept already, so left out', leftOut)));
}
/** Why nothing was added, when a save wasn't applied. `text` is the file the memories were added to. */
function refused(save: Exclude<MemorySave, {
    kind: 'would' | 'saved';
}>, text: string, memories: readonly string[]): string {
    switch (save.kind) {
        case 'changed_since':
            return 'Your memory changed meanwhile, so nothing was added. Try again.';
        case 'failed':
            return save.message;
        case 'not_saved': {
            // The broker counts the bullets already kept too.
            const memory = memories[save.bullet - documentBullets(text).length - 1];
            return memory === undefined ? `Nothing was added: ${revealedText(save.reason)}.` : `Nothing was added. “${revealedText(opening(memory))}”: ${revealedText(save.reason)}.`;
        }
    }
}
/** How `memory` begins, enough to find it by. */
function opening(memory: string): string {
    const characters = [...memory.split('\n', 1).join('')];
    return characters.length > 80 ? `${characters.slice(0, 80).join('')}…` : characters.join('');
}
/** Adds what was `given` once the owner confirms, all or none, and says how it went: under its own kind, or `chosen`. Whether any was added. */
async function add(ctx: AppContext, port: MemoryDetailsPort, chosen: Kind, given: readonly FoundMemory[]): Promise<boolean> {
    const kept = await port.readDocument();
    if (kept.kind !== 'read') {
        ctx.toast(UNREAD[kept.kind], true);
        return false;
    }
    // What's kept in the same words already, all of them, isn't added again.
    const already = new Set(documentBullets(kept.text).map(bullet => bullet.words));
    const leftOut = given.filter(memory => already.has(memory.words)).map(memory => memory.words);
    const groups = KINDS.map(kind => ({ kind, memories: given.filter(memory => (memory.kind ?? chosen) === kind && !already.has(memory.words)).map(memory => memory.words) })).filter(group => group.memories.length > 0);
    const memories = groups.flatMap(group => group.memories);
    if (memories.length === 0) {
        ctx.toast('Hatchling keeps all of that already, so nothing was added.');
        return false;
    }
    const text = withImported(kept.text, groups);
    const would = await port.saveDocument(text, kept.version, false);
    if (would.kind !== 'would') {
        ctx.toast(would.kind === 'saved' ? 'Hatchling answered with something else, so nothing is confirmed. Open Memory to check.' : refused(would, kept.text, memories), true);
        return false;
    }
    if (would.changed + would.forgotten > 0 || would.kept !== memories.length) {
        ctx.toast('Nothing was added: Hatchling would change more than what you’re adding.', true);
        return false;
    }
    const left = leftOut.length === 0 ? '' : ` ${leftOut.length} of what you gave ${leftOut.length === 1 ? 'is kept already, so it’s' : 'are kept already, so they’re'} left out: the end of the list says which.`;
    const agreed = await new Promise<boolean>(resolve => ctx.dialogs.confirm(`Add ${counted(memories.length)}?`, `Read them here first: the agent is given them from the next chat on. You can forget one on the Memory page.${left}`, () => resolve(true), { label: `Add ${counted(memories.length)}`, cancelled: () => resolve(false), detail: review(groups, leftOut) }));
    if (!agreed)
        return false;
    const saved = await port.saveDocument(text, kept.version, true);
    if (saved.kind === 'saved') {
        ctx.toast(`Added ${counted(saved.kept)}.`);
        return true;
    }
    ctx.toast(saved.kind === 'would' ? 'Hatchling answered with something else, so nothing is confirmed. Open Memory to check.' : refused(saved, kept.text, memories), true);
    return false;
}
/** Asks for the memories to import, and adds them as the owner confirms. What's typed stays until they're added. */
export function importMemory(ctx: AppContext): void {
    const port = ctx.memoryDetails;
    if (port === undefined)
        return;
    const file = h('input', { type: 'file', accept: '.md,.txt,text/plain,text/markdown', 'aria-label': 'Choose memory file' });
    const words = textareaField('Memory to import', 'body', '', 8);
    const submit = h('button', { type: 'submit', class: 'button primary' }, 'Review and add');
    const form = h('form', { class: 'stack' }, h('p', { class: 'muted text-small' }, 'Paste notes or choose a text file. Each line becomes one memory, with what’s indented under its bullet. What’s under a heading Hatchling uses, such as “About your work”, stays under it. Don’t include passwords, codes, tokens or payment details.'), file, words, selectField('Keep the rest under', 'kind', KINDS.map(kind => ({ value: kind, label: kind })), KINDS[0]), submit);
    const ref = ctx.dialogs.open('Import memory', form, 'memory-import-dialog');
    file.addEventListener('change', () => {
        const selected = file.files?.[0];
        if (!selected)
            return;
        if (selected.size > MOST) {
            ctx.toast('Choose a text file of at most 48 KB.', true);
            file.value = '';
            return;
        }
        void selected.text().then((text) => {
            const body = form.querySelector<HTMLTextAreaElement>('[name="body"]');
            if (body)
                body.value = text;
        }).catch(() => ctx.toast('That file could not be read. Paste the notes instead.', true));
    });
    form.addEventListener('submit', (event) => {
        event.preventDefault();
        const memories = importedMemories(valueOf(form, 'body'));
        if (memories.length === 0) {
            ctx.toast('Write at least one memory first.', true);
            return;
        }
        submit.disabled = true;
        void add(ctx, port, KINDS.find(kind => kind === valueOf(form, 'kind')) ?? KINDS[0], memories).then((added) => {
            submit.disabled = false;
            if (added)
                ref.close();
        });
    });
}
