// A memory the owner writes or changes on the Memory page, in their own words
// (#612). It's saved as an edit of the MEMORY file is (WO-059): the broker is
// asked first what the save would do, and it's sent only when that is this one
// memory added or changed. What stopped it is said beside the words, which are
// kept for this session, form open or not, until they're saved.
//
// A save the broker didn't confirm may have been one. Until the memory has been
// read again, nothing here is called unsaved or unchanged.
import type { AppContext } from '../../app/context.js';
import { h, valueOf } from '../../components/dom.js';
import { unlessPressed } from '../../components/press.js';
import { button, selectField, textareaField } from '../../components/ui.js';
import type { CommandResult } from '../../protocol/models.js';
import type { DocumentBullet, MemoryDetailsPort, MemorySave } from '../../session/memory.js';
import { documentBullets, MEMORY_KINDS, sameWordsKey, trimmed, withBullet, withoutBullet } from '../../session/memory.js';
import { revealedText } from '../approvals/fields.js';
import { UNREAD } from '../library/memory-viewer.js';
/** The most one memory's words hold, in UTF-8 bytes: MAX_PROPOSAL_BYTES in the broker's memory_keep.rs. */
const MOST_WORDS = 1000;
/** The most a MEMORY file saved to Hatchling holds, in bytes: MAX_SAVE_BYTES in its memory_document.rs. */
const MOST_FILE = 48 * 1024;
const NOTHING = 'Nothing was saved.';
const MAYBE = 'What you saved before may or may not be kept.';
const OFFLINE = 'Hatchling isn’t connected. Your words stay here.';
const UNCONFIRMED = 'Hatchling didn’t confirm that save.';
const FIND_OUT = 'Save again to find out: nothing is kept twice.';
const SPACING = 'Only its spacing is different, and Hatchling keeps a memory as it was when only that changes. There’s nothing to save.';
/** The button that adds one: where the keyboard goes when a memory saved can't be shown. */
export const ADD_ID = 'memory-add';
/** The place on the page of the memory `id`. */
export function entryId(id: string): string {
    return `memory-entry-${id}`;
}
/** A memory being changed: as the MEMORY file had it when it was opened, and its kind, null when none is recorded. */
interface Changing {
    readonly id: string;
    readonly words: string;
    readonly kind: string | null;
}
/** What a save asks for: `words` under the heading `kind`, a new memory or in place of the one that's `changing`. */
interface Asked {
    readonly words: string;
    readonly kind: string;
    readonly changing: Changing | null;
}
/** The form a draft is open in. */
interface View {
    readonly isOpen: () => boolean;
    readonly close: () => void;
    readonly show: (said: string | null) => void;
}
/** What the owner is writing. */
interface Draft {
    words: string;
    kind: string;
    changing: Changing | null;
    /** The memory as it was when the words were written over it: `changing` is that memory now. */
    from: Changing | null;
    /** Whether it's Add a note that gives it back, not a memory's Edit. */
    isNew: boolean;
    /** Whether the owner asked here to forget the memory it changes, and wrote nothing in it since. */
    isForgotten: boolean;
    /** A save sent and not confirmed: it may have been one. */
    tried: Asked | null;
    busy: boolean;
    view: View | null;
}
const FIRST_KIND = 'About you';
const fresh = (changing: Changing | null): Draft => ({ words: changing?.words ?? '', kind: changing === null ? FIRST_KIND : changing.kind ?? '', changing, from: changing, isNew: changing === null, isForgotten: false, tried: null, busy: false, view: null });
/** Each app's drafts, the first written first. */
const drafts = new WeakMap<AppContext, Set<Draft>>();
const isUnsaved = (draft: Draft): boolean => draft.tried !== null || (trimmed(draft.words) !== '' && (draft.changing === null || draft.words !== draft.changing.words || draft.kind !== (draft.changing.kind ?? '')));
const isSameNote = (one: Pick<Asked, 'words' | 'kind'>, other: Asked): boolean => sameWordsKey(one.words) === sameWordsKey(other.words) && one.kind === other.kind;
/** The owner's own memories as the page lists them; none when the list wasn't read. */
function listedIn(ctx: AppContext, port: MemoryDetailsPort): readonly Changing[] | null {
    return port.listed() === 'read' ? ctx.state.memory.filter(({ id }) => id.startsWith('user/')).map(({ id, body }) => ({ id, words: body, kind: port.of(id)?.kind ?? null })) : null;
}
/**
 * Brings the closed drafts up to what's kept, as `kept` says. A save not
 * confirmed that's there was one: its words are saved, or a change of it from
 * now on. And words for a memory the owner forgot here go with it.
 */
function settle(ctx: AppContext, kept: readonly Changing[] | null): void {
    for (const draft of kept === null ? [] : drafts.get(ctx) ?? []) {
        if (draft.busy || draft.view?.isOpen())
            continue;
        const made = draft.tried === null ? undefined : madeBy(draft.tried, kept ?? []);
        if (draft.tried !== null && made !== undefined) {
            if (isSameNote(draft, draft.tried))
                drop(ctx, draft);
            draft.tried = null;
            draft.changing = draft.from = made;
        }
        if (draft.isForgotten && !kept?.some(({ id }) => id === draft.changing?.id))
            drop(ctx, draft);
    }
}
/** The unsaved drafts of `ctx`. */
function unsaved(ctx: AppContext): readonly Draft[] {
    return [...drafts.get(ctx) ?? []].filter(isUnsaved);
}
/** Whether a note or a change to one is written here and not saved, or not known to be. */
export function hasUnsavedNotes(ctx: AppContext): boolean {
    const kept = ctx.memoryDetails ? listedIn(ctx, ctx.memoryDetails) : null;
    settle(ctx, kept);
    // One in an open form stays there as it is, saved or not.
    return unsaved(ctx).some(draft => draft.tried === null || !isSameNote(draft, draft.tried) || madeBy(draft.tried, kept ?? []) === undefined);
}
function drop(ctx: AppContext, draft: Draft): void {
    drafts.get(ctx)?.delete(draft);
}
function keep(ctx: AppContext, draft: Draft): void {
    drafts.set(ctx, new Set([...unsaved(ctx), draft]));
}
/**
 * Forgets the memories `ids`, as `forget` does, and what was being written of
 * them: words the owner forgot aren't given back. If it can't be told whether
 * they're forgotten, that goes once they're off the list.
 */
export async function forgetting(ctx: AppContext, port: MemoryDetailsPort | undefined, ids: readonly string[], forget: () => Promise<CommandResult>): Promise<CommandResult> {
    const theirs = (): readonly Draft[] => unsaved(ctx).filter(({ changing }) => changing !== null && ids.includes(changing.id));
    const mark = (): void => {
        settle(ctx, port ? listedIn(ctx, port) : null);
        for (const draft of theirs())
            draft.isForgotten = true;
    };
    mark();
    const result = await forget();
    // One opened as it was being forgotten, too.
    mark();
    for (const draft of result.ok ? theirs() : [])
        drop(ctx, draft);
    return result;
}
/** The memories the file `text` has with a reference, each kind by the heading it's under. */
function inFile(text: string): readonly Changing[] {
    return text.split('\n## ').flatMap((section) => {
        const kind = MEMORY_KINDS.find(({ label }) => label === section.split('\n', 1).join(''))?.label ?? null;
        return documentBullets(section).flatMap(({ id, words }) => id === null ? [] : [{ id, words, kind }]);
    });
}
/** The memory that `asked` made, when it's among `kept`: a change of words makes a new one, of a kind alone doesn't. */
function madeBy({ words, kind, changing }: Asked, kept: readonly Changing[]): Changing | undefined {
    const key = sameWordsKey(words);
    const isMove = changing !== null && key === sameWordsKey(changing.words);
    return kept.find(now => sameWordsKey(now.words) === key && (isMove ? now.id === changing.id && now.kind === kind : now.id !== changing?.id));
}
/** How a save went. */
type Outcome = {
    readonly went: 'saved';
    /** The memory's id now, null when it can't be told. */
    readonly id: string | null;
    readonly said: string;
} | {
    /** Not saved, or not known to be: why, and what can be done in the form. */
    readonly went: 'not';
    readonly why: string;
    readonly next?: string;
} | {
    /** Not saved, and what it would change isn't what the form has: it's `changing` from now on. */
    readonly went: 'moved';
    readonly why: string;
    readonly next: string;
    readonly changing: Changing | null;
    /** Whether `changing` is as an earlier save here left it, not as something else did. */
    readonly isOwn: boolean;
};
const not = (why: string, next?: string): Outcome => next === undefined ? { went: 'not', why } : { went: 'not', why, next };
const bytes = (text: string): number => new TextEncoder().encode(text).length;
/** What was typed, as it's kept: no spaces around it, and no tabs, which the broker doesn't take. */
function typed(text: string): string {
    return trimmed(text.replaceAll('\r\n', '\n').replaceAll('\t', ' '));
}
/** How much room is left for `words`, in letters: each of an accent, an emoji or another script takes that of more than one. */
export function roomFor(words: string): string {
    const left = MOST_WORDS - bytes(words);
    const letters = Math.abs(left) === 1 ? '1 letter' : `${Math.abs(left)} letters`;
    return left < 0 ? `Too long by about ${letters}. Shorten it, or make it two notes.` : `Room for about ${letters} more. Accents, emoji and other scripts take more room.`;
}
/** Why what's asked isn't sent at all; null when it may be. */
function unfit({ words }: Asked): string | null {
    if (words === '')
        return 'Write the note first.';
    if (bytes(words) > MOST_WORDS)
        return roomFor(words);
    return /<!--\s*m:/u.test(words) ? 'Take out “<!-- m:”: Hatchling marks the memories in your MEMORY file with it.' : null;
}
/** Why saving what's asked would change nothing, or can't be done yet; null when it would. */
function idle({ words, kind, changing }: Asked): string | null {
    if (changing !== null && kind === (changing.kind ?? '') && sameWordsKey(words) === sameWordsKey(changing.words))
        return words === changing.words ? 'It’s kept like that already, so there’s nothing to save.' : SPACING;
    return kind === '' ? 'Choose what kind of thing it is.' : null;
}
/** How `memory` begins, enough to find it by. */
export function opening(memory: string): string {
    const characters = [...memory.split('\n', 1).join('')];
    return revealedText(characters.length > 60 ? `${characters.slice(0, 60).join('')}…` : characters.join(''));
}
/** What a save that worked is said to be, by what the file `text` has now. */
function savedAs({ words, kind, changing }: Asked, text: string): string {
    if (changing === null)
        return 'Added to your memory.';
    if (sameWordsKey(words) === sameWordsKey(changing.words))
        return `Moved to “${kind}”.${words === changing.words ? '' : ' Its spacing stays as it was: Hatchling doesn’t change a memory for that alone.'}`;
    return inFile(text).every(({ id }) => id !== changing.id) ? 'Changed.' : 'Your new words are kept, and the old ones still are too. Forget those if you don’t need them.';
}
/** Why nothing was saved, of a save the broker didn't apply. `sent` is the file's memories as sent, this one last. */
function refused(save: Extract<MemorySave, {
    kind: 'not_saved';
}>, sent: readonly DocumentBullet[]): Outcome {
    const other = save.bullet === sent.length ? undefined : sent[save.bullet - 1];
    const reason = revealedText(save.reason);
    return not(other === undefined ? `Not saved: ${reason}.` : `Not saved, because of another memory, “${opening(other.words)}”: ${reason}.`);
}
const wasKept = (made: Changing): string => `What you saved before was kept: “${opening(made.words)}”, under “${made.kind ?? 'Other'}”.`;
const CHANGE_IT = 'Save again to change it to what’s here now.';
/** What came of the save `tried`, by the file `text`: none when it isn't there. `asked` is what the form has now. */
function settled(tried: Asked | null, asked: Asked, text: string): Outcome | undefined {
    const made = tried === null ? undefined : madeBy(tried, inFile(text));
    if (tried === null || made === undefined)
        return undefined;
    return isSameNote(asked, tried)
        ? { went: 'saved', id: made.id, said: 'It was saved the first time.' }
        : { went: 'moved', why: wasKept(made), next: CHANGE_IT, changing: made, isOwn: true };
}
/** What "is no longer kept" goes on with, for a memory the MEMORY file doesn't have: one that can't be read isn't in it either (#1571). The list is read again to know. */
async function orUnread(port: MemoryDetailsPort): Promise<string> {
    await port.opened();
    return (port.unreadable?.() ?? 0) > 0 ? ' or can’t be read now' : '';
}
/**
 * Saves what's `asked` of the draft. Null when the owner closed the form before
 * anything was sent to be saved, as `isOpen` says.
 */
async function save(ctx: AppContext, port: MemoryDetailsPort, draft: Draft, asked: Asked, isOpen: () => boolean): Promise<Outcome | null> {
    const { words, kind, changing } = asked;
    const { tried } = draft;
    const offline = (): boolean => ctx.delivery.connection.kind !== 'ready';
    const lead = tried === null ? NOTHING : MAYBE;
    if (offline())
        return not(`${lead} ${OFFLINE}`);
    const file = await port.readDocument();
    if (!isOpen())
        return null;
    if (file.kind !== 'read')
        return not(`${lead} ${offline() ? OFFLINE : UNREAD[file.kind]}`);
    const before = settled(tried, asked, file.text);
    draft.tried = null;
    if (before !== undefined)
        return before;
    const why = idle(asked);
    if (why !== null)
        return not(why);
    const key = sameWordsKey(words);
    const twin = documentBullets(file.text).find(bullet => bullet.id !== changing?.id && sameWordsKey(bullet.words) === key);
    if (twin !== undefined)
        return not(`Hatchling keeps those words already${twin.words === words ? '' : ', spaced differently'}, so there’s nothing to save.`);
    if (changing !== null) {
        const now = inFile(file.text).find(({ id }) => id === changing.id);
        if (now === undefined)
            return { went: 'moved', why: `That memory is no longer kept${await orUnread(port)}, so nothing was changed.`, next: 'Save again to add these words as a new note.', changing: null, isOwn: false };
        if (now.words !== changing.words || now.kind !== changing.kind)
            return { went: 'moved', why: `That memory changed meanwhile, so nothing was saved. It’s now “${opening(now.words)}”, under “${now.kind ?? 'Other'}”.`, next: 'Save again to put these words in its place.', changing: now, isOwn: false };
    }
    // The same words, spaced otherwise, are the same memory to the broker: only its kind changes.
    const isMove = changing !== null && key === sameWordsKey(changing.words);
    const text = changing === null ? withBullet(file.text, kind, words, null) : withBullet(withoutBullet(file.text, changing.id), kind, isMove ? changing.words : words, changing.id);
    if (bytes(text) > MOST_FILE)
        return not(`${NOTHING} Your MEMORY file would be over the 48 KB Hatchling keeps.`, 'Forget something you don’t need first.');
    const changedSince = (now: string): Outcome => settled(tried, asked, now) ?? not('Your memory changed just now, so nothing was saved.', 'Try again.');
    const would = await port.saveDocument(text, file.version, false);
    if (!isOpen())
        return null;
    if (would.kind === 'changed_since')
        return changedSince(would.text);
    if (would.kind === 'not_saved')
        return refused(would, documentBullets(text));
    if (would.kind === 'failed')
        return not(`${NOTHING} ${offline() ? OFFLINE : would.message}`);
    if (would.kind === 'would' && (would.forgotten !== 0 || would.kept !== (changing === null ? 1 : 0) || would.changed !== (changing === null ? 0 : 1)))
        return not(`${NOTHING} Hatchling would change more than this one memory.`);
    // From here on it may be saved, whatever is heard of it.
    draft.tried = asked;
    const saved = would.kind === 'saved' ? would : await port.saveDocument(text, file.version, true);
    if (saved.kind === 'saved' || saved.kind === 'changed_since' || saved.kind === 'not_saved')
        draft.tried = null;
    if (saved.kind === 'saved')
        return { went: 'saved', id: madeBy(asked, inFile(saved.text))?.id ?? null, said: savedAs(asked, saved.text) };
    if (saved.kind === 'changed_since')
        return changedSince(saved.text);
    if (saved.kind === 'not_saved')
        return refused(saved, documentBullets(text));
    const message = saved.kind === 'failed' ? ` ${saved.message}` : '';
    const now = offline() ? null : await port.readDocument();
    void port.opened();
    if (now?.kind !== 'read')
        return not(`Hatchling didn’t confirm it, so it may or may not be saved.${message}`, FIND_OUT);
    const made = settled(asked, asked, now.text);
    if (made !== undefined) {
        draft.tried = null;
        return made.went === 'saved' ? { ...made, said: savedAs(asked, now.text) } : made;
    }
    // Nothing is still on its way once Hatchling has said it couldn't.
    if (saved.kind === 'failed' && saved.answered) {
        draft.tried = null;
        return not(isMove ? `Its kind wasn’t changed.${message} A memory kept before Hatchling recorded kinds can be given one only along with new words.` : `${NOTHING}${message}`);
    }
    return not(`Hatchling didn’t confirm it, and it isn’t in your memory now.${message}`, 'Save again to try once more: nothing is kept twice.');
}
/** Shows the memory saved under `kind`, now `id`, on the page, the keyboard on it. */
function show(ctx: AppContext, id: string | null, kind: string, message: string): void {
    if (MEMORY_KINDS.find(each => each.id === ctx.ui.keptFilter)?.label !== kind)
        ctx.ui.keptFilter = 'all';
    ctx.render();
    const listed = ctx.state.memory.some(entry => entry.id === id);
    ctx.toast(listed ? message : `${message} It’s listed here once Hatchling reads your memory again.`);
    document.getElementById(listed && id !== null ? entryId(id) : ADD_ID)?.focus();
}
/** Saves the draft as it stands, and says how it went: in its form, or as a passing note once that's closed. */
async function submit(ctx: AppContext, port: MemoryDetailsPort, draft: Draft, asked: Asked): Promise<void> {
    const { view } = draft;
    draft.busy = true;
    view?.show(null);
    const outcome = await save(ctx, port, draft, asked, () => view?.isOpen() === true);
    draft.busy = false;
    // Closed meanwhile, it may have been opened again: that's where it's said.
    const open = draft.view?.isOpen() ? draft.view : null;
    if (outcome === null) {
        open?.show(draft.tried === null ? 'Nothing was saved, because the form was closed first. Your words are kept here.' : `${MAYBE} ${FIND_OUT}`);
        return;
    }
    if (outcome.went === 'saved') {
        drop(ctx, draft);
        open?.close();
        if (open)
            show(ctx, outcome.id, asked.kind, outcome.said);
        else
            ctx.toast(outcome.said);
        return;
    }
    // Forgotten meanwhile, its words aren't kept.
    if (!open && draft.isForgotten && (drafts.get(ctx)?.has(draft) !== true || (outcome.went === 'moved' && outcome.changing === null))) {
        drop(ctx, draft);
        ctx.toast(draft.tried === null ? outcome.why : UNCONFIRMED, true);
        return;
    }
    const said = outcome.next === undefined ? outcome.why : `${outcome.why} ${outcome.next}`;
    if (outcome.went === 'moved') {
        draft.changing = outcome.changing;
        draft.isNew = outcome.changing === null;
        if (draft.isNew || outcome.isOwn)
            draft.from = outcome.changing;
        draft.kind ||= FIRST_KIND;
        keep(ctx, draft);
        if (open) {
            open.close();
            openForm(ctx, port, draft, said, false);
            return;
        }
    }
    if (open)
        open.show(said);
    else
        ctx.toast(`${draft.tried === null ? outcome.why : UNCONFIRMED} Your words are kept: choose ${draft.changing === null ? 'Add a note' : 'Edit, or Add a note if it’s gone'}.`, true);
}
/** Opens the form on `draft`, with `said` beside its words. */
function openForm(ctx: AppContext, port: MemoryDetailsPort, draft: Draft, said: string | null = null, isBack = true): void {
    const { changing } = draft;
    const isKept = isBack && isUnsaved(draft);
    const area = textareaField('Note', 'body', draft.words, 6);
    const room = h('p', { class: 'muted text-small', id: 'memory-note-room' }, roomFor(typed(draft.words)));
    const told = h('p', { class: 'memory-note-said', id: 'memory-note-said', role: 'alert' });
    const label = changing === null ? 'Save note' : 'Save change';
    const send = h('button', { class: 'button primary', type: 'submit' }, label);
    const kinds = [...(changing !== null && changing.kind === null ? [{ value: '', label: 'Choose a kind' }] : []), ...MEMORY_KINDS.map(kind => ({ value: kind.label, label: kind.label }))];
    // One from before Hatchling recorded kinds is given one only as its words change.
    const fixed = changing !== null && port.of(changing.id)?.recorded === false ? changing : null;
    const hint = fixed === null ? null : h('p', { class: 'muted text-small', id: 'memory-note-kind' }, 'It’s from before Hatchling recorded kinds. To give it one, change its words too.');
    const about = changing === null
        ? 'The agent is given it from the next chat on. It’s kept in your MEMORY file, in your words.'
        : 'The agent is given your words in place of the old ones from the next chat on. Why it was kept and when it applies stay as they are.';
    const startOver = button('Start over', () => {
        if (draft.busy)
            return;
        drop(ctx, draft);
        ref.close();
        openForm(ctx, port, fresh(changing !== null && ctx.state.memory.some(entry => entry.id === changing.id) ? changing : null));
    }, { variant: 'link' });
    const wait = h('span', { id: 'memory-note-wait' });
    startOver.setAttribute('aria-describedby', wait.id);
    const over = h('p', { class: 'memory-note-kept muted text-small' }, `Kept from before${draft.tried === null ? ', and not saved yet' : ''}. `, startOver, wait);
    const form = h('form', { class: 'stack memory-note' }, h('p', { class: 'muted text-small' }, `${about} Never include passwords, codes, tokens, or card and account numbers.`), isKept ? over : null, area, room, selectField('Kind', 'kind', kinds, draft.kind), hint, told, send);
    const input = form.querySelector<HTMLTextAreaElement>('[name="body"]');
    const select = form.querySelector<HTMLSelectElement>('[name="kind"]');
    const fixKind = (): void => {
        if (fixed === null || !select)
            return;
        select.disabled = sameWordsKey(draft.words) === sameWordsKey(fixed.words);
        if (select.disabled)
            draft.kind = select.value = '';
    };
    input?.setAttribute('aria-describedby', `${room.id} ${told.id}`);
    input?.setAttribute('autofocus', '');
    if (hint)
        select?.setAttribute('aria-describedby', hint.id);
    input?.addEventListener('input', () => {
        draft.words = input.value;
        // Written on after a Forget that failed, the words are wanted.
        draft.isForgotten = false;
        room.textContent = roomFor(typed(input.value));
        fixKind();
    });
    select?.addEventListener('change', () => {
        // What's being saved is what was sent.
        if (draft.busy)
            select.value = draft.kind;
        else
            draft.kind = select.value;
    });
    /** Says why nothing was saved: each time as something new, so it's read aloud again. */
    const tell = (why: string | null, reconnects = true): void => {
        stop();
        const offers = why !== null && reconnects && ctx.delivery.connection.kind !== 'ready';
        told.replaceChildren(...(why === null ? [] : [h('span', {}, why), ...(offers ? [again()] : [])]));
        // The app comes back by itself too, and then this isn't so any more.
        if (!offers)
            return;
        const back = (): void => {
            if (ctx.delivery.connection.kind !== 'ready' || stop !== ended)
                return;
            // The way back goes, and the keyboard with it.
            if (told.contains(document.activeElement))
                send.focus();
            tell(connected());
        };
        const unsubscribe = ctx.delivery.subscribe(() => { unlessPressed(back); });
        const ended = (): void => { unsubscribe(); };
        stop = ended;
    };
    /** Ends what listens for the connection. */
    let stop = (): void => { };
    const connected = (): string => `Connected again. ${draft.tried !== null ? `${MAYBE} ${FIND_OUT}` : 'Nothing is saved yet.'}`;
    /** The way back from here: the page's own is behind this. */
    const again = (): HTMLElement => button('Reconnect', () => {
        send.focus();
        tell('Connecting to Hatchling…', false);
        // Asked for at once, and answered later: said once it's one or the other.
        const look = (): void => {
            const { kind } = ctx.delivery.connection;
            if (hasSaid || (kind === 'reconnecting' && form.isConnected))
                return;
            hasSaid = true;
            tell(kind === 'ready' ? connected() : `${draft.tried !== null ? MAYBE : NOTHING} ${OFFLINE}`);
        };
        let hasSaid = false;
        stop = ctx.delivery.subscribe(look);
        void ctx.delivery.reconnect().then(look);
    }, { variant: 'link' });
    fixKind();
    keep(ctx, draft);
    const ref = ctx.dialogs.open(changing === null ? 'Add a note' : 'Edit memory', form);
    const draw = (why: string | null): void => {
        // Not `disabled`, which would put the keyboard nowhere.
        for (const control of [send, startOver])
            if (draft.busy)
                control.setAttribute('aria-disabled', 'true');
            else
                control.removeAttribute('aria-disabled');
        wait.textContent = draft.busy ? ' Not while it’s being saved.' : '';
        if (input)
            input.readOnly = draft.busy;
        send.textContent = draft.busy ? 'Saving…' : label;
        tell(why);
    };
    draft.view = { isOpen: () => form.isConnected, close: ref.close, show: draw };
    draw(said ?? (draft.tried !== null && !draft.busy ? `${MAYBE} ${FIND_OUT}` : null));
    form.addEventListener('submit', (event) => {
        event.preventDefault();
        if (draft.busy)
            return;
        draft.words = valueOf(form, 'body');
        draft.kind = valueOf(form, 'kind');
        const asked: Asked = { words: typed(draft.words), kind: draft.kind, changing: draft.changing };
        // Whether it changes anything can't be told while an earlier save may have been one.
        const why = unfit(asked) ?? (draft.tried === null ? idle(asked) : null);
        if (why === null)
            void submit(ctx, port, draft, asked);
        else
            tell(draft.tried === null ? why : `${MAYBE} ${why}`, false);
    });
}
/** Asks for a memory in the owner's words, and adds it: in the words they were writing, if they were. Those of a memory no longer kept are given back here too. */
export function addNote(ctx: AppContext, port: MemoryDetailsPort): void {
    const kept = listedIn(ctx, port);
    settle(ctx, kept);
    const mine = unsaved(ctx);
    const draft = mine.find(({ isNew }) => isNew) ?? (kept === null ? undefined : mine.find(({ changing }) => !kept.some(({ id }) => id === changing?.id))) ?? fresh(null);
    const made = draft.isNew && draft.tried === null ? draft.changing : null;
    if (made !== null) {
        draft.isNew = false;
        openForm(ctx, port, draft, `${wasKept(made)} ${CHANGE_IT}`);
        return;
    }
    if (draft.tried === null && !draft.busy) {
        draft.changing = draft.from = null;
        draft.isNew = true;
    }
    draft.kind ||= FIRST_KIND;
    openForm(ctx, port, draft);
}
/** The memory being read to be changed. */
let reading: string | null = null;
/** Whether the memory `id` is being read to be changed. */
export function isOpening(id: string): boolean {
    return reading === id;
}
/**
 * Opens the memory `id` to be changed, its words whole, as the MEMORY file has
 * them: the list cuts a long one. Not once another was chosen, or another page
 * or dialog was opened, while it was read.
 */
export async function correctNote(ctx: AppContext, port: MemoryDetailsPort, id: string): Promise<void> {
    if (reading === id)
        return;
    if (ctx.delivery.connection.kind !== 'ready') {
        ctx.toast('Hatchling isn’t connected, so this can’t be changed now.', true);
        return;
    }
    reading = id;
    ctx.render();
    const file = await port.readDocument();
    if (reading !== id)
        return;
    reading = null;
    ctx.render();
    if (ctx.ui.route !== 'memory' || document.querySelector('dialog:modal') !== null)
        return;
    if (file.kind !== 'read') {
        ctx.toast(UNREAD[file.kind], true);
        return;
    }
    const kept = inFile(file.text);
    settle(ctx, kept);
    const draft = unsaved(ctx).find(({ changing }) => changing?.id === id) ?? null;
    const now = kept.find(each => each.id === id);
    if (now === undefined) {
        const said = `That memory is no longer kept${await orUnread(port)}.`;
        ctx.toast(draft === null ? said : `${said} The words you were writing are: choose Add a note once it’s off this list.`, true);
        return;
    }
    if (draft === null || draft.busy || draft.tried !== null) {
        openForm(ctx, port, draft ?? fresh(now));
        return;
    }
    const isSame = now.words === draft.from?.words && now.kind === draft.from.kind;
    draft.changing = now;
    draft.isNew = false;
    openForm(ctx, port, draft, isSame ? null : `That memory changed after you wrote this. It’s now “${opening(now.words)}”, under “${now.kind ?? 'Other'}”. Save to put these words in its place.`);
}
