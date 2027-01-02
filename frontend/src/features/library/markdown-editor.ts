import type { AppContext } from '../../app/context.js';
import { h } from '../../components/dom.js';
import { button, markdown } from '../../components/ui.js';
export type MarkdownFormat = 'bold' | 'italic' | 'h1' | 'h2' | 'h3' | 'bullet' | 'number';
export interface TextEdit {
    value: string;
    start: number;
    end: number;
}
/** Selection-preserving Markdown formatting. No HTML editing or document.execCommand. */
export function formatMarkdown(value: string, start: number, end: number, format: MarkdownFormat): TextEdit {
    const from = Math.max(0, Math.min(start, value.length));
    const to = Math.max(from, Math.min(end, value.length));
    if (format === 'bold' || format === 'italic') {
        const token = format === 'bold' ? '**' : '*';
        const selected = value.slice(from, to);
        if (from >= token.length && value.slice(from - token.length, from) === token && value.slice(to, to + token.length) === token)
            return { value: value.slice(0, from - token.length) + selected + value.slice(to + token.length), start: from - token.length, end: to - token.length };
        return { value: value.slice(0, from) + token + selected + token + value.slice(to), start: from + token.length, end: to + token.length };
    }
    const lineStart = from === 0 ? 0 : value.lastIndexOf('\n', from - 1) + 1;
    const nextBreak = value.indexOf('\n', to);
    const lineEnd = nextBreak === -1 ? value.length : nextBreak;
    const prefix = format === 'h1' ? '# ' : format === 'h2' ? '## ' : format === 'h3' ? '### ' : format === 'bullet' ? '- ' : '1. ';
    const lines = value.slice(lineStart, lineEnd).split('\n');
    const remove = lines.every((line) => format === 'number' ? /^\d+\. /u.test(line) : line.startsWith(prefix));
    const result = lines.map((line, index) => remove ? (format === 'number' ? line.replace(/^\d+\. /u, '') : line.slice(prefix.length)) : (format === 'number' ? `${index + 1}. ` : prefix) + line.replace(/^(?:#{1,6}|[-*]|\d+\.) /u, '')).join('\n');
    return { value: value.slice(0, lineStart) + result + value.slice(lineEnd), start: lineStart, end: lineStart + result.length };
}
interface Draft {
    value: string;
    /** The document it was made from, and that document's version: the two go together, and stay so however often it's closed and opened (#1606). */
    original: string;
    version: string | undefined;
    editing: boolean;
    start: number;
    end: number;
}
const drafts = new WeakMap<AppContext, Map<string, Draft>>();
/** Called only after a confirmed workspace reset. Never carry deleted drafts into new fixtures. */
export function clearDocumentDrafts(ctx: AppContext): void { drafts.delete(ctx); }
/** An edit that isn't saved, as it goes on: its text, and the document and version it's made from now. */
export interface GoesOn {
    readonly content: string;
    readonly original: string;
    readonly version: string;
}
export interface MarkdownDocument {
    key: string;
    compactToolbar?: boolean;
    label?: string;
    content(): string;
    /** The version of `content`, for one that's saved by it. */
    version?(): string;
    about?: string;
    /** Saves `content`, made from the document `original` of `version`: whether it was, or what the edit goes on as when it wasn't. */
    save(content: string, original: string, version?: string): Promise<boolean | GoesOn>;
    /** Only read: no Edit, no formatting (WO-059 slice 1). */
    readOnly?: boolean;
    /** What the read view shows of the source, when it isn't all of it (WO-059: a bullet's hidden reference). */
    shown?(content: string): string;
    /** Once saved, show the document as it now is, not the draft saved (WO-059: Hatchling writes the new bullets' references). */
    reread?: boolean;
    /** How a run of the read view's text is shown, when not as itself (memory: its hidden characters). */
    reveal?: (text: string) => Node;
    /** What the read view shows under each of the source's bullets, by its place (memory: where it came from). Not part of the file. */
    underBullets?(content: string): (index: number) => Node | null;
}
/** Direct Markdown editing with a read view. Unsaved drafts survive closing/switching in this session. */
export function createMarkdownEditor(ctx: AppContext, document: MarkdownDocument): {
    root: HTMLElement;
    toolbar: HTMLElement;
    edit(): void;
} {
    let cache = drafts.get(ctx);
    if (!cache) {
        cache = new Map();
        drafts.set(ctx, cache);
    }
    const kept = cache;
    const fresh = (): Draft => ({ value: document.content(), original: document.content(), version: document.version?.(), editing: false, start: 0, end: 0 });
    const savedDraft = kept.get(document.key);
    let draft = savedDraft && savedDraft.value !== savedDraft.original ? savedDraft : fresh();
    const goesOnAs = (next: Draft): void => { draft = next; kept.set(document.key, draft); };
    goesOnAs(draft);
    const root = h('div', { class: 'document-workspace' });
    const toolbar = h('div', { class: 'document-format-toolbar', role: 'toolbar', 'aria-label': 'Document formatting' });
    let input: HTMLTextAreaElement | null = null;
    let saving = false;
    const remember = (): void => {
        if (input) {
            draft.value = input.value;
            draft.start = input.selectionStart;
            draft.end = input.selectionEnd;
            kept.set(document.key, draft);
        }
    };
    const draw = (): void => {
        toolbar.replaceChildren();
        const formats: readonly {
            id: MarkdownFormat;
            text: string;
            label: string;
        }[] = [
            { id: 'bold', text: 'B', label: 'Bold' }, { id: 'italic', text: 'I', label: 'Italic' },
            { id: 'h1', text: 'H1', label: 'Heading 1 (H1)' }, { id: 'h2', text: 'H2', label: 'Heading 2 (H2)' }, { id: 'h3', text: 'H3', label: 'Heading 3 (H3)' },
            { id: 'bullet', text: '• ≡', label: 'Bulleted list' }, { id: 'number', text: '1 ≡', label: 'Numbered list' },
        ];
        const tools = h('div', { class: 'format-buttons' });
        for (const format of formats) {
            const control = button(format.text, () => {
                remember();
                draft.editing = true;
                const next = formatMarkdown(draft.value, draft.start, draft.end, format.id);
                draft.value = next.value;
                draft.start = next.start;
                draft.end = next.end;
                draw();
                input?.focus({ preventScroll: true });
                input?.setSelectionRange(next.start, next.end);
            }, { variant: 'ghost', className: `format-${format.id}`, disabled: saving });
            control.setAttribute('aria-label', format.label);
            // B, I and the lists' marks are pictures of what they do, not words.
            if (!format.label.endsWith(`(${format.text})`))
                control.replaceChildren(h('span', { 'aria-hidden': 'true' }, format.text));
            control.dataset['tooltip'] = format.label;
            control.addEventListener('pointerdown', (event) => { remember(); event.preventDefault(); });
            tools.append(control);
        }
        // Only read, there's nothing to format: a format would start an edit.
        if (!document.readOnly)
            toolbar.append(tools);
        if (draft.editing) {
            toolbar.append(button('Cancel edits', () => {
                // A save on its way can't be called back: what it answers would bring the edit back.
                if (saving)
                    return;
                goesOnAs(fresh());
                draw();
            }, { variant: 'ghost', disabled: saving }), button(saving ? 'Saving…' : 'Save document', () => {
                if (saving)
                    return;
                remember();
                saving = true;
                const value = draft.value;
                draw();
                void document.save(value, draft.original, draft.version).then((went) => {
                    saving = false;
                    // Another draft, never this one changed: opened again meanwhile, the document still shows the old text, which mustn't be taken for made from the new version. Cancelled or changed there, that's what is kept.
                    const isKept = kept.get(document.key)?.value === value;
                    if (went === true)
                        draft = document.reread ? fresh() : { ...draft, original: value, value, editing: false };
                    else if (went !== false)
                        draft = { ...draft, value: went.content, original: went.original, version: went.version };
                    if (isKept)
                        kept.set(document.key, draft);
                    draw();
                }).catch(() => { saving = false; ctx.toast('The document could not be saved. Your draft is still here.', true); draw(); });
            }, { variant: 'primary', disabled: saving }));
        }
        else if (!document.compactToolbar && !document.readOnly)
            toolbar.append(button('Edit document', () => { draft.editing = true; draw(); input?.focus({ preventScroll: true }); }, { variant: 'ghost', icon: 'edit' }));
        const paper = h('div', { class: 'editor-reading-column' });
        if (document.about)
            paper.append(h('aside', { class: 'document-about' }, markdown(document.about)));
        if (draft.editing) {
            input = h('textarea', { class: 'markdown-editor direct-markdown', 'aria-label': document.label ?? 'Markdown content', spellcheck: false, disabled: saving });
            input.value = draft.value;
            const status = h('p', { class: 'draft-status', role: 'status' }, draft.value === draft.original ? 'Markdown · private local document' : 'Unsaved draft · kept for this session');
            input.addEventListener('input', () => { remember(); status.textContent = draft.value === draft.original ? 'Markdown · private local document' : 'Unsaved draft · kept for this session'; });
            input.addEventListener('select', remember);
            input.addEventListener('keydown', (event) => {
                if ((event.metaKey || event.ctrlKey) && ['b', 'i', 's'].includes(event.key.toLowerCase())) {
                    event.preventDefault();
                    if (event.key.toLowerCase() === 's')
                        toolbar.querySelector<HTMLButtonElement>('.primary')?.click();
                    else
                        tools.querySelector<HTMLButtonElement>(event.key.toLowerCase() === 'b' ? '.format-bold' : '.format-italic')?.click();
                }
            });
            paper.append(status, input);
        }
        else {
            input = null;
            paper.append(markdown(document.shown ? document.shown(draft.value) : draft.value, true, { links: ctx.state.mode === 'scripted', openArtifact: (id) => ctx.openArtifact(id), ...(document.reveal ? { reveal: document.reveal } : {}), ...(document.underBullets ? { underBullet: document.underBullets(draft.value) } : {}) }));
        }
        root.replaceChildren(paper);
    };
    draw();
    return { root, toolbar, edit: () => { draft.editing = true; draw(); input?.focus({ preventScroll: true }); } };
}
