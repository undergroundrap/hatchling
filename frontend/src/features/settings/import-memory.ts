// Bringing memories in on a real install (#526): the owner's own words, typed
// or from a text file, each line one memory. They're saved as an edit of the
// MEMORY file is (WO-059): the broker says first what it would do, and what's
// added is only ever added. A file can't change or forget what's kept.
import type { AppContext } from '../../app/context.js';
import type { MemoryDetailsPort, MemorySave } from '../../session/memory.js';
import { h, valueOf } from '../../components/dom.js';
import { selectField, textareaField } from '../../components/ui.js';
import { bulletIds, readable } from '../../session/memory.js';
import { revealedText } from '../approvals/fields.js';
import { UNREAD } from '../library/memory-viewer.js';
/** The most a MEMORY file saved to Hatchling holds, in bytes. */
const MOST = 48 * 1024;
/** The kinds a memory is kept under, by the MEMORY file's own headings. */
const KINDS = ['About you', 'How you want it to work', 'About your work', 'Where something is'] as const;
/**
 * The memories in `text`: each line one, without its bullet or number, and an
 * indented line the rest of the one before it. Headings, rules and empty
 * lines are none. Nor is what's in a comment: that's how the MEMORY file
 * names a memory that's kept, and an import names none.
 */
export function importedMemories(text: string): string[] {
    const found: string[] = [];
    let open = false;
    for (const line of text.replaceAll('\r\n', '\n').replace(/<!--[\s\S]*?(?:-->|$)/gu, '').split('\n')) {
        const words = line.trim();
        if (/^[-*•+]?$/u.test(words) || /^#{1,6}(?:\s|$)/u.test(words) || /^(?:[-*_]\s*){3,}$/u.test(words)) {
            open = false;
            continue;
        }
        const bullet = /^(?:[-*•+]|\d{1,3}[.)])\s+(.*)$/u.exec(words)?.[1];
        if (bullet === undefined && open && /^(?: {2}|\t)/u.test(line))
            found.push(`${found.pop() ?? ''} ${words}`);
        else
            found.push(bullet ?? words);
        open = true;
    }
    return [...new Set(found)];
}
/** The MEMORY file `text` with `memories` added at its end, under `kind`. */
export function withImported(text: string, kind: string, memories: readonly string[]): string {
    return `${text.trimEnd()}\n\n## ${kind}\n\n${memories.map(memory => `- ${memory}\n`).join('')}`;
}
/** The most memories named before they're added: the rest are counted. */
const NAMED = 8;
/** What's about to be added, each in quotes, hidden characters shown. */
function named(memories: readonly string[]): string {
    const rest = memories.length - NAMED;
    return `${memories.slice(0, NAMED).map(memory => `“${revealedText(memory)}”`).join(', ')}${rest > 0 ? ` and ${rest} more` : ''}`;
}
function counted(memories: number): string {
    return memories === 1 ? '1 memory' : `${memories} memories`;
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
            const memory = memories[save.bullet - bulletIds(text).length - 1];
            return memory === undefined ? `Nothing was added: ${revealedText(save.reason)}.` : `Nothing was added. “${revealedText(memory)}”: ${revealedText(save.reason)}.`;
        }
    }
}
/** Adds `memories` under `kind` once the owner confirms, all or none, and says how it went. Whether they were added. */
async function add(ctx: AppContext, port: MemoryDetailsPort, kind: string, given: readonly string[]): Promise<boolean> {
    const kept = await port.readDocument();
    if (kept.kind !== 'read') {
        ctx.toast(UNREAD[kept.kind], true);
        return false;
    }
    // What's kept in the same words already isn't added again.
    const already = new Set(readable(kept.text).split('\n').filter(line => line.startsWith('- ')).map(line => line.slice(2).trim()));
    const memories = given.filter(memory => !already.has(memory));
    if (memories.length === 0) {
        ctx.toast('Hatchling keeps all of that already, so nothing was added.');
        return true;
    }
    const text = withImported(kept.text, kind, memories);
    const would = await port.saveDocument(text, kept.version, false);
    if (would.kind !== 'would') {
        ctx.toast(would.kind === 'saved' ? 'Hatchling answered with something else, so nothing is confirmed. Open Memory to check.' : refused(would, kept.text, memories), true);
        return false;
    }
    if (would.changed + would.forgotten > 0 || would.kept !== memories.length) {
        ctx.toast('Nothing was added: Hatchling would change more than what you’re adding.', true);
        return false;
    }
    const agreed = await new Promise<boolean>(resolve => ctx.dialogs.confirm(`Add ${counted(memories.length)}?`, `Under “${kind}”: ${named(memories)}. The agent is given them from the next chat on. You can forget one on the Memory page.`, () => resolve(true), { label: `Add ${counted(memories.length)}`, cancelled: () => resolve(false) }));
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
    const form = h('form', { class: 'stack' }, h('p', { class: 'muted text-small' }, 'Paste notes or choose a text file. Each line becomes one memory. Don’t include passwords, codes, tokens or payment details.'), file, words, selectField('Keep them under', 'kind', KINDS.map(kind => ({ value: kind, label: kind })), KINDS[0]), submit);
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
        void add(ctx, port, valueOf(form, 'kind'), memories).then((added) => {
            submit.disabled = false;
            if (added)
                ref.close();
        });
    });
}
