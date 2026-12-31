import type { AppContext, UiState } from '../../app/context.js';
import { h, valueOf } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { button, emptyState, field, markdown, menu, pill, tabs, textareaField, toggle } from '../../components/ui.js';
import type { CommandResult, DeepReadonly, MemoryEntry } from '../../protocol/models.js';
import type { LoopLeftView, MemoryDetail, MemoryDetailsPort, MemoryModeView } from '../../session/memory.js';
import { MEMORY_KINDS, unreadableSaid } from '../../session/memory.js';
import type { ReviewEntry, ReviewPort } from '../../session/review.js';
import { waitingIn } from '../../session/review.js';
import { connectionNote, listStanding } from '../connection/standing.js';
import { onlyWhenMeant } from '../../components/settled.js';
import { reviewFields, revealedText, revealedValue } from '../approvals/fields.js';
import { appendSaid, saidLink } from './said.js';
import { chatsKeeping } from '../chat/chat-memory.js';
import { ADD_ID, addNote, correctNote, entryId, forgetting, isOpening, opening } from './note.js';
import { withCommands } from '../../components/commands.js';
const filters: readonly {
    id: UiState['memoryFilter'];
    label: string;
}[] = [{ id: 'profile', label: 'Profile' }, { id: 'people', label: 'People' }, { id: 'memory', label: 'Memory bank' }, { id: 'preferences', label: 'Preferences' }, { id: 'logs', label: 'Source logs' }];
export function renderMemory(ctx: AppContext): HTMLElement {
    if (ctx.state.mode === 'live')
        return liveMemory(ctx);
    const page = h('div', { class: 'page memory-page reading-wide', 'data-scroll': 'memory' }, h('header', { class: 'page-header' }, h('h1', {}, 'Memory'), button('Add a note', () => editMemory(ctx, ''), { icon: 'plus', variant: 'primary' })), h('p', { class: 'page-intro muted' }, 'Continuity without the secrets. Everything here is a labeled sample.'), tabs(filters, ctx.ui.memoryFilter, (id) => { ctx.ui.memoryFilter = id; ctx.render(); }));
    const entries = ctx.state.memory.filter((entry) => entry.kind === ctx.ui.memoryFilter).toSorted((a, b) => ctx.ui.memoryFilter === 'people' ? b.closeness - a.closeness : b.date.localeCompare(a.date));
    if (!entries.length)
        page.append(emptyState('memory', 'No entries in this view.'));
    for (const entry of entries) {
        page.append(h('article', { class: 'memory-entry', 'data-motion': `memory-${entry.id}` }, h('header', {}, h('div', {}, h('h2', {}, entry.title), h('time', { class: 'tiny muted' }, entry.date)), entry.kind === 'logs' ? h('span', { class: 'pill' }, 'Append-only') : menu(`Manage ${entry.title}`, [{ label: 'Edit entry', icon: 'edit', action: () => editMemory(ctx, entry.id) }, { label: 'Delete entry', icon: 'trash', danger: true, action: () => ctx.dialogs.confirm('Delete this memory entry?', 'This removes the compact note from this workspace. It does not rewrite append-only source logs.', () => { void ctx.run({ type: 'memory.delete', id: entry.id }); }, { label: 'Delete entry', danger: true }) }])), markdown(entry.body, true, { links: ctx.state.mode === 'scripted' })));
    }
    page.append(h('div', { class: 'notice muted' }, icon('lock', 20), 'Passwords, codes, tokens, card and account numbers do not belong in memory. Keep only the existence and protected location of a secret.'));
    return page;
}
/** The kept memories the page can show. */
const keptFilters: readonly {
    id: UiState['keptFilter'];
    label: string;
}[] = [{ id: 'all', label: 'All' }, ...MEMORY_KINDS, { id: 'none', label: 'No kind' }, { id: 'automatic', label: 'Kept automatically' }];
/** Whether the page lists a memory, of which it knows `detail`, under `filter`. One whose kind Hatchling didn't say has none. */
function isIn(detail: MemoryDetail | undefined, filter: UiState['keptFilter']): boolean {
    switch (filter) {
        case 'all': return true;
        case 'automatic': return detail?.automatic === true;
        case 'none': return (detail?.kind ?? null) === null;
        default: return detail?.kind === MEMORY_KINDS.find(({ id }) => id === filter)?.label;
    }
}
/**
 * The owner's choice (WO-057): whether what the agent asks to remember is
 * kept at once, from a conversation that read nothing from outside, or
 * asked first. Only their own click here or in Settings sets it. None
 * until the broker has said, or when it keeps no memory.
 */
export function memoryModeToggle(ctx: AppContext, after: () => void): HTMLElement | null {
    const port = ctx.memoryDetails;
    const mode = port?.mode();
    if (!port || mode === undefined || mode === 'unread' || mode === 'off')
        return null;
    return h('div', { class: 'settings-group memory-mode' }, toggle('Keep what you tell it automatically', mode === 'automatic', (automatic) => {
        void port.setMode(automatic).then((result) => { ctx.toast(result.message, !result.ok); after(); });
    }, 'At once, at most 20 a day, each said in the chat. From a conversation that read something from outside, only your own sentence, when you ask in so many words (“please remember that”), or a lasting wish of yours (“from now on …”). Off, the agent asks you first every time.'));
}
/** The page's intro, by the mode the broker said; none said, neither mode's. */
const INTRO: Readonly<Record<MemoryModeView, string>> = {
    automatic: 'What the agent is given in every chat and scheduled run, but for side chats you keep separate. What you tell it about yourself is kept at once, and the chat says so. If the conversation read something from outside, only what you ask it to remember in so many words is, and a lasting wish of yours, both word for word. The rest waits here for you, and so does anything that repeats what a skill says. Forget anything here, and edit what’s yours.',
    ask: 'What the agent is given in every chat and scheduled run, but for side chats you keep separate. It asks to remember something when you tell it about yourself, and it’s kept only once you approve the words. Forget anything here, and edit what’s yours.',
    unread: 'What the agent is given in every chat and scheduled run, but for side chats you keep separate. Forget anything here, and edit what’s yours.',
    off: 'What the agent is given in every chat and scheduled run, but for side chats you keep separate. Forget anything here, and edit what’s yours.',
};
/** How something comes to be kept, by the mode the broker said. */
const HOW_KEPT: Readonly<Partial<Record<MemoryModeView, string>>> = {
    automatic: 'Tell the agent something about yourself worth keeping: it’s kept, and the chat says so. Or add a note here.',
    ask: 'Tell the agent something about yourself worth keeping: it asks to remember it, and you approve. Or add a note here.',
};
/**
 * Connected to Hatchling: what the agent is given, each as approved or kept
 * automatically, and changed or forgotten here. The owner adds one in their
 * own words; the agent asks in the chat, and it's kept at once or once the
 * owner approves. It says only what it read (#835): a list it couldn't read is said to be,
 * never "nothing kept", and a mode the broker hasn't said isn't described.
 */
function liveMemory(ctx: AppContext): HTMLElement {
    const port = ctx.memoryDetails;
    const mode = port?.mode() ?? 'unread';
    const listed = port?.listed() ?? 'unread';
    const page = h('div', { class: 'page memory-page reading-wide', 'data-scroll': 'memory' }, h('header', { class: 'page-header' }, h('h1', { id: TITLE_ID, tabindex: -1 }, 'Memory'), port && listed !== 'off' ? button('Add a note', () => addNote(ctx, port), { icon: 'plus', variant: 'primary', id: ADD_ID }) : null), h('p', { class: 'page-intro muted' }, INTRO[mode]));
    const kept = ctx.state.memory.length > 0;
    const unreadable = unreadableSaid(port?.unreadable?.() ?? 0);
    const lost = connectionNote(ctx, kept || listed === 'read');
    if (lost)
        page.append(lost);
    const toSaid = saidLink(ctx);
    if (toSaid)
        page.append(toSaid);
    const choice = memoryModeToggle(ctx, () => ctx.render());
    if (choice)
        page.append(choice);
    appendLoop(ctx, page);
    appendMap(ctx, page);
    appendReview(ctx, page);
    const standing = port === undefined || listed === 'off' || lost ? null : listStanding(ctx, { name: 'memory', listed, shown: kept, kind: 'ideas', again: () => port.retry().then(() => port.listed() === 'read'), id: 'memory-retry', detail: kept ? 'This is what it last read.' : 'What’s kept isn’t shown until it can be read.' });
    if (standing)
        page.append(standing);
    if (unreadable !== null)
        page.append(h('p', { class: 'notice', role: 'status', 'data-motion': 'memory-unreadable' }, unreadable));
    if (listed === 'off')
        page.append(emptyState('memory', 'Hatchling keeps no memory on this install.', 'Its configuration doesn’t give it a place (HATCHLING_MEMORY_DIR).'));
    else if (listed === 'read' && !kept && unreadable === null)
        page.append(emptyState('memory', 'Nothing kept yet.', HOW_KEPT[mode]));
    const filter = ctx.ui.keptFilter;
    const shown = ctx.state.memory.filter((entry) => isIn(port?.of(entry.id), filter));
    if (kept) {
        const some = keptFilters.filter(({ id }) => id !== 'none' || filter === 'none' || ctx.state.memory.some((entry) => isIn(port?.of(entry.id), 'none')));
        page.append(tabs(some, filter, (id) => { ctx.ui.keptFilter = id; ctx.render(); }));
    }
    if (kept && !shown.length)
        page.append(filter === 'automatic'
            ? emptyState('memory', 'Nothing kept automatically.', 'What the agent kept at once, from what you said, is listed here.')
            : emptyState('memory', 'Nothing of this kind.', 'All lists everything that’s kept.'));
    for (const [at, entry] of shown.entries())
        page.append(h('article', { class: 'memory-entry', id: entryId(entry.id), 'data-motion': `memory-${entry.id}`, tabindex: -1 }, h('header', {}, h('div', {}, h('p', {}, revealedValue(entry.body)), h('time', { class: 'tiny muted' }, entry.date)), h('div', { class: 'memory-entry-actions' }, port ? editButton(ctx, port, entry) : null, forgetButton(ctx, entry, shown[at + 1] ?? shown[at - 1]))), ...memoryDetails(ctx, entry.id)));
    const elsewhere = chatsKeeping(ctx);
    if (elsewhere)
        page.append(elsewhere);
    appendForgotten(ctx, page);
    appendSaid(ctx, page);
    page.append(h('div', { class: 'notice muted' }, icon('lock', 20), 'Passwords, codes, tokens, card and account numbers don’t belong in memory: say no if the agent ever asks to keep one.'));
    return page;
}
/** The page's heading: where the keyboard goes when the last memory is forgotten. */
const TITLE_ID = 'memory-title';
const forgetId = (id: string): string => `memory-forget-${id}`;
/** Forgets one memory, once the owner confirms. The keyboard goes on to `next`'s button, or the heading when there's none. */
function forgetButton(ctx: AppContext, entry: DeepReadonly<MemoryEntry>, next: DeepReadonly<MemoryEntry> | undefined): HTMLElement {
    const forget = button('Forget', () => ctx.dialogs.confirm(`Forget “${opening(entry.body)}”?`, 'The agent isn’t given it from the next chat on, and your messages that say all of it are deleted for good. This can’t be undone.', () => { void forgetting(ctx, ctx.memoryDetails, [entry.id], () => ctx.run({ type: 'memory.delete', id: entry.id })); }, { label: 'Forget', danger: true }), { variant: 'ghost', id: forgetId(entry.id) });
    forget.setAttribute('data-focus-next', next ? `${forgetId(next.id)} ${TITLE_ID}` : TITLE_ID);
    forget.setAttribute('aria-label', `Forget: ${revealedText(entry.title)}`);
    return forget;
}
/** Changes one memory's words or kind. None for one the MEMORY file doesn't hold: only the owner's own are in it. */
function editButton(ctx: AppContext, port: MemoryDetailsPort, entry: DeepReadonly<MemoryEntry>): HTMLElement | null {
    if (!entry.id.startsWith('user/'))
        return null;
    const opening = isOpening(entry.id);
    const edit = button(opening ? 'Opening…' : 'Edit', () => { void correctNote(ctx, port, entry.id); }, { variant: 'ghost', id: `memory-edit-${entry.id}` });
    edit.setAttribute('aria-label', `${opening ? 'Opening' : 'Edit'}: ${revealedText(entry.title)}`);
    return edit;
}
/**
 * What the agent forgot in the last 30 days (WO-068), each with a way to
 * keep it again as it was. Nothing until read, and nothing when none is: a
 * list that couldn't be read says so.
 */
function appendForgotten(ctx: AppContext, page: HTMLElement): void {
    const port = ctx.memoryDetails;
    const forgotten = port?.forgotten();
    if (!port || !forgotten)
        return;
    if (forgotten.kind !== 'read') {
        if (forgotten.kind === 'failed')
            page.append(h('p', { class: 'notice muted' }, 'Hatchling couldn’t read what the agent forgot.'));
        return;
    }
    if (!forgotten.entries.length)
        return;
    const said = (result: CommandResult): void => { ctx.toast(result.message, !result.ok); ctx.render(); };
    page.append(h('h2', { class: 'idea-section-title', 'data-motion': 'head-forgotten', id: FORGOTTEN_ID, tabindex: -1 }, 'Forgotten by the agent'), h('p', { class: 'muted', 'data-motion': 'head-forgotten-about' }, 'What the agent forgot in the last 30 days, at your word or once you approved it. Restore one to keep it again as it was. Your messages that said it stay deleted.'));
    for (const entry of forgotten.entries) {
        const restore = (): void => {
            if (restoring.has(entry.id))
                return;
            restoring.add(entry.id);
            ctx.render();
            void port.restore(entry.id).then(said).finally(() => { restoring.delete(entry.id); ctx.render(); });
        };
        page.append(h('article', { class: 'memory-entry memory-forgotten', 'data-motion': `forgotten-${entry.id}` }, h('header', {}, h('div', {}, h('p', {}, revealedValue(entry.body)), h('time', { class: 'tiny muted' }, entry.date)), button('Restore', restore, { variant: 'ghost', disabled: restoring.has(entry.id) }))));
    }
}
/** The heading of what the agent forgot, for Settings to lead to. */
export const FORGOTTEN_ID = 'memory-forgotten';
/** The forgotten memories with a restore on its way: their button waits for the answer, so a second click can't send a second restore. */
const restoring = new Set<string>();
/**
 * The memory loop (WO-058): what it last did, and the owner's switch for
 * it. Nothing until the broker has said; a report it couldn't read says so.
 */
function appendLoop(ctx: AppContext, page: HTMLElement): void {
    const port = ctx.memoryDetails;
    const loop = port?.loop();
    if (!port || !loop)
        return;
    if (loop.kind !== 'read') {
        if (loop.kind === 'failed')
            page.append(h('p', { class: 'notice muted' }, 'Hatchling couldn’t say what the memory loop last did.'));
        return;
    }
    const said = (result: CommandResult): void => { ctx.toast(result.message, !result.ok); ctx.render(); };
    // Run it now (#846), not an hour after the last chat: only while it's on.
    const now = loop.on ? h('div', { class: 'action-row' }, button('Tidy now', () => {
        // Emptied first: the same words there again wouldn't be read out (#1539).
        ctx.hear('');
        void port.runLoop(ctx.hear).then(said);
    }, { variant: 'secondary', id: 'memory-loop-now' })) : null;
    // What it passes over (#806), never silently: and the owner's say over it.
    const waits = loop.elsewhere === null ? null : h('p', { class: 'memory-loop-report muted' }, loop.elsewhere);
    const left = leftOut(port, loop.left, said);
    // A try that came to nothing is said, beside what the last one that didn't has done (#1539).
    const nothing = loop.nothing === null ? null : h('p', { class: 'memory-loop-report', id: 'memory-loop-nothing' }, loop.nothing);
    const { reads } = loop;
    const all = reads === null ? null : toggle(`Read all my messages with ${reads.name}`, reads.on, (on) => {
        void port.setLoopReads(reads.server, on).then(said);
    }, `On, ${reads.name} may be given messages you sent to another model, one on this computer included: by the memory loop, and when the agent searches what you’ve said. Off, it’s given only those you sent there.`);
    page.append(h('div', { class: 'settings-group memory-loop' }, h('p', { class: 'memory-loop-report' }, loop.said), nothing, left, waits, now, all, toggle('Tidy memory in the background', loop.on, (on) => {
        void port.setLoop(on).then(said);
    }, 'An hour after you last chat, Hatchling merges duplicates, corrects what you’ve changed and asks about what may be out of date. Off, it does none of it.')));
}
/** The list of what the memory loop left out. */
const LEFT_ID = 'memory-loop-left';
/** What the memory loop left out (WO-081): the day and why, and what the owner said there once they ask for it. Null when there's nothing. */
function leftOut(port: MemoryDetailsPort, left: readonly LoopLeftView[], said: (result: CommandResult) => void): HTMLElement | null {
    if (left.length === 0)
        return null;
    const shows = (id: string): HTMLElement => button('Show what you said', () => {
        void port.showLeft(id).then((result) => {
            if (!result.ok)
                said(result);
        });
    }, { variant: 'ghost' });
    const rows = left.map(({ why, day, message, words }) => h('li', {}, h('p', {}, day === null ? why : `${day}: ${why}`), words !== null ? h('blockquote', {}, revealedValue(words)) : message !== null ? shows(message) : h('p', { class: 'muted' }, 'That message isn’t kept.')));
    const details = h('details', { class: 'more-said', id: LEFT_ID }, h('summary', {}, `What it left out (${left.length})`), h('ul', {}, ...rows));
    // The page is drawn anew as a message is shown: it stays open.
    const before = document.getElementById(LEFT_ID);
    details.open = before instanceof HTMLDetailsElement && before.open;
    return details;
}
/**
 * The memory map (WO-062): how much is kept, where it came from, how much
 * the agent can be shown at once, and the MEMORY file against its limits.
 * The bar is split by source, each part named in words beside it, never by
 * colour alone. Nothing until the broker has said.
 */
function appendMap(ctx: AppContext, page: HTMLElement): void {
    const usage = ctx.memoryDetails?.usage();
    if (!usage)
        return;
    if (usage.kind !== 'read') {
        if (usage.kind === 'failed')
            page.append(h('p', { class: 'notice muted' }, 'Hatchling couldn’t measure your memory just now.'));
        return;
    }
    const map = h('section', { class: 'memory-map', 'aria-labelledby': 'memory-map-title' }, h('h2', { id: 'memory-map-title' }, 'Your memory, measured'), h('p', { class: 'memory-map-health' }, usage.health));
    if (usage.items > 0) {
        const bar = h('div', { class: 'memory-map-bar', 'aria-hidden': true });
        usage.sources.forEach((source, place) => {
            bar.append(h('span', { class: `memory-map-part memory-map-part-${place % 6}`, style: `width: ${(source.share * 100).toFixed(2)}%` }));
        });
        const legend = h('ul', { class: 'memory-map-legend' }, ...usage.sources.map((source, place) => h('li', {}, h('span', { class: `memory-map-swatch memory-map-part-${place % 6}`, 'aria-hidden': true }), `${source.label}: ${source.items} ${source.items === 1 ? 'memory' : 'memories'}`)));
        map.append(h('p', { class: 'tiny muted' }, `${usage.items} ${usage.items === 1 ? 'memory' : 'memories'}, ${usage.size}, by where they came from:`), bar, legend);
        map.append(h('table', { class: 'memory-map-scopes' }, h('thead', {}, h('tr', {}, h('th', { scope: 'col' }, 'Kept for'), h('th', { scope: 'col' }, 'Memories'), h('th', { scope: 'col' }, 'Size'), h('th', { scope: 'col' }, 'Last used'), h('th', { scope: 'col' }, 'Last changed'))), h('tbody', {}, ...usage.scopes.map(scope => h('tr', {}, h('th', { scope: 'row' }, scope.label), h('td', {}, String(scope.items)), h('td', {}, scope.size), h('td', {}, scope.lastUsed), h('td', {}, scope.lastChanged))))));
    }
    map.append(h('p', { class: 'tiny muted' }, usage.file));
    page.append(map);
}
/**
 * What background work proposed and may not apply on its own: waiting for
 * the owner, then kept as they decided. Only their click here decides one.
 */
function appendReview(ctx: AppContext, page: HTMLElement): void {
    const port = ctx.review;
    const list = port?.current();
    if (!port || !list)
        return;
    // What it last said still waits, though it couldn't be read again.
    if (list.kind === 'failed')
        page.append(h('p', { class: 'notice' }, ...withCommands(list.detail)));
    const said = (result: CommandResult): void => { ctx.toast(result.message, !result.ok); ctx.render(); };
    const waiting = waitingIn(list);
    const decided = list.entries.filter((entry) => entry.state !== 'waiting');
    if (waiting.length)
        page.append(h('h2', { class: 'idea-section-title', 'data-motion': 'head-waiting' }, 'Waiting for you'), h('p', { class: 'muted', 'data-motion': 'head-waiting-about' }, 'Hatchling may not apply these on its own. Nothing changes until you approve one.'));
    for (const entry of waiting.filter(entry => entry.candidates.length > 0))
        page.append(tidyEntry(ctx, port, entry, said));
    for (const entry of waiting.filter(entry => entry.candidates.length === 0))
        page.append(reviewEntry(entry, h('div', { class: 'action-row' }, button('Approve', () => ctx.dialogs.confirm(...approving(entry), () => { void port.decide(entry.id, true).then(said); }, { label: 'Approve', isAnswer: true }), { variant: 'primary' }), button('Reject', () => { void port.decide(entry.id, false).then(said); }, { variant: 'ghost' }))));
    if (decided.length)
        page.append(h('h2', { class: 'idea-section-title', 'data-motion': 'head-decided' }, 'Decided'));
    for (const entry of decided)
        page.append(reviewEntry(entry, entry.candidates.length ? h('ul', { class: 'memory-tidy' }, ...entry.candidates.map(candidate => h('li', {}, h('p', {}, revealedValue(candidate.words)), h('p', { class: 'tiny muted' }, candidate.outcome)))) : h('p', { class: 'outcome-copy' }, entry.outcome)));
    if (list.entries.length)
        page.append(h('h2', { class: 'idea-section-title', 'data-motion': 'head-kept' }, 'Kept'));
}
/** What's asked before a proposal is approved, and what approving it does. */
function approving(entry: ReviewEntry): [
    title: string,
    description: string
] {
    if (entry.forgets === 'message')
        return ['Delete this message of yours?', 'It’s deleted at once, for good, and can’t be restored. What the model already read in the conversation that’s open, and an older backup, still have it.'];
    if (entry.forgets === 'memory')
        return ['Forget this?', 'It’s forgotten at once, and the agent isn’t given it from the next chat on. You can restore it here for 30 days. Your messages that say all of it are deleted for good.'];
    return entry.atOnce
        ? ['Remember this?', 'Unless it holds a secret you’ve saved in Hatchling, it’s kept at once, and the agent is given it from your next message on.']
        : ['Approve this change?', 'Hatchling applies it the next time that work runs, once it has checked that nothing it would change has changed since.'];
}
/** The places on each waiting tidy the owner ticked to forget, kept across redraws. */
const ticked = new Map<string, Set<number>>();
/** The tidies with a decision on its way: their boxes and buttons wait for the answer, so a second click can't send a second decision. */
const deciding = new Set<string>();
/**
 * A tidy (WO-062): each memory with why it's proposed and a box to forget
 * it. Nothing is ticked at first, and nothing is forgotten until the owner
 * confirms; keeping them all is one click.
 */
function tidyEntry(ctx: AppContext, port: ReviewPort, entry: ReviewEntry, said: (result: CommandResult) => void): HTMLElement {
    const chosen = ticked.get(entry.id) ?? new Set<number>();
    ticked.set(entry.id, chosen);
    const busy = deciding.has(entry.id);
    const send = (places: number[]): void => {
        if (deciding.has(entry.id))
            return;
        deciding.add(entry.id);
        ctx.render();
        // A tidy names its memories by their words alone.
        const words = places.map(place => entry.candidates[place]?.words);
        void forgetting(ctx, ctx.memoryDetails, ctx.state.memory.filter(({ body }) => words.includes(body)).map(({ id }) => id), () => port.tidy(entry.id, places)).then((result) => { ticked.delete(entry.id); said(result); }).finally(() => { deciding.delete(entry.id); ctx.render(); });
    };
    const rows = entry.candidates.map((candidate, place) => {
        const box = h('input', { type: 'checkbox', checked: chosen.has(place), disabled: busy, 'aria-label': `Forget: ${revealedText(candidate.words)}` });
        box.addEventListener('change', () => {
            if (box.checked)
                chosen.add(place);
            else
                chosen.delete(place);
        });
        return h('li', {}, h('label', { class: 'memory-tidy-choice' }, box, h('span', {}, 'Forget')), h('div', {}, h('p', {}, revealedValue(candidate.words)), h('p', { class: 'tiny muted' }, candidate.why)));
    });
    const forget = (): void => {
        const places = [...chosen].sort((a, b) => a - b);
        if (!places.length) {
            ctx.toast('Tick the memories to forget first, or keep them all.', true);
            return;
        }
        ctx.dialogs.confirm(places.length === 1 ? 'Forget this memory?' : `Forget these ${places.length} memories?`, 'The agent isn’t given them from the next chat on, and the rest are kept and not proposed again. This can’t be undone.', () => { send(places); }, { label: 'Forget', danger: true });
    };
    const keepAll = (): void => { send([]); };
    return reviewEntry(entry, h('div', {}, h('ul', { class: 'memory-tidy' }, ...rows), h('div', { class: 'action-row' }, button('Forget the ticked ones', forget, { variant: 'primary', disabled: busy }), button('Keep them all', keepAll, { variant: 'ghost', disabled: busy }))));
}
/** The id of the proposal `id` on the page, for a page that leads to it. */
export const reviewId = (id: string): string => `review-${id}`;
function reviewEntry(entry: ReviewEntry, footer: HTMLElement): HTMLElement {
    // The list is read again as it's shown: another can come where this one was.
    const answers = footer.querySelector<HTMLElement>('.action-row') ?? footer;
    if (entry.state === 'waiting')
        onlyWhenMeant(answers, `review ${entry.id} ${entry.change}`);
    return h('article', { class: 'memory-entry', id: reviewId(entry.id), tabindex: -1, 'data-review-state': entry.state, 'data-motion': `review-${entry.id}` }, h('header', {}, h('div', {}, h('p', {}, revealedValue(entry.change)), h('time', { class: 'tiny muted' }, entry.date)), pill(entry.kind)), entry.why ? h('p', { class: 'muted' }, revealedValue(entry.why)) : null, entry.fields.length ? reviewFields(entry.fields) : null, footer);
}
/**
 * What the page says of a kept memory beyond its words: its kind, whether
 * it's known not to be so, why and when it applies, what it replaced,
 * where it came from and when it was confirmed; and, when its day has
 * come, whether it's still so, which only the owner's click confirms.
 */
function memoryDetails(ctx: AppContext, id: string): HTMLElement[] {
    const detail = ctx.memoryDetails?.of(id);
    if (!detail)
        return [];
    const port = ctx.memoryDetails;
    const said = (result: CommandResult): void => { ctx.toast(result.message, !result.ok); ctx.render(); };
    const pills = [detail.automatic ? 'Kept automatically' : null, detail.byLoop ? 'Tidied by the memory loop' : null, detail.kind, detail.absence ? 'Known not to be so' : null].filter((label): label is string => label !== null);
    const lines: HTMLElement[] = [];
    if (pills.length)
        lines.push(h('div', { class: 'metadata' }, ...pills.map((label) => pill(label))));
    // The agent's words, each hidden character shown as its code point, as
    // on an approval card: a memory kept before they were refused may hold
    // them.
    if (detail.why)
        lines.push(h('p', { class: 'muted' }, 'Why: ', revealedValue(detail.why)));
    if (detail.howToApply)
        lines.push(h('p', { class: 'muted' }, 'When it applies: ', revealedValue(detail.howToApply)));
    if (detail.description)
        lines.push(h('p', { class: 'muted' }, 'The agent’s description, shown in its index: ', revealedValue(detail.description)));
    if (detail.replaces && detail.bringsBack !== null && port)
        lines.push(setAside(ctx, port, detail.bringsBack, detail.replaces));
    else if (detail.replaces)
        lines.push(h('p', { class: 'muted' }, 'It replaced “', revealedValue(detail.replaces), '”'));
    if (detail.merged.length)
        lines.push(h('p', { class: 'muted' }, 'It took the place of: ', ...detail.merged.flatMap((words, at) => [at ? ', “' : '“', revealedValue(words), '”'])));
    // Retired by a chain of corrections or merges (#1153), shown only here.
    if (detail.earlier.length)
        lines.push(h('p', { class: 'muted' }, 'Before that: ', ...detail.earlier.flatMap((words, at) => [at ? ', “' : '“', revealedValue(words), '”'])));
    lines.push(h('p', { class: 'tiny muted' }, detail.confirmed ? `${detail.origin}. ${detail.confirmed}.` : `${detail.origin}.`));
    if (detail.due && port) {
        // Who asked, and why (#857): the loop's reason is its model's words.
        const asked = detail.loopAsked === null
            ? [h('p', {}, 'Is this still so? You asked to be asked by now.')]
            : [h('p', {}, 'Is this still so? The memory loop asks.'), ...(detail.loopAsked ? [h('p', { class: 'muted' }, 'Its reason: ', revealedValue(detail.loopAsked))] : [])];
        lines.push(h('div', { class: 'notice' }, ...asked, h('div', { class: 'action-row' }, button('Still so', () => { void port.confirm(id).then(said); }, { variant: 'primary' }))));
    }
    return lines;
}
/** The wish `older`, `words`, that a newer one took the place of (WO-081): the owner may bring it back, or forget it. */
function setAside(ctx: AppContext, port: MemoryDetailsPort, older: string, words: string): HTMLElement {
    const bring = (): void => {
        if (restoring.has(older))
            return;
        restoring.add(older);
        ctx.render();
        void port.restore(older).then((result) => { ctx.toast(result.message, !result.ok); }).finally(() => { restoring.delete(older); ctx.render(); });
    };
    const forget = (): void => { ctx.dialogs.confirm(`Forget “${opening(words)}”?`, 'It can’t be brought back then, and your messages that say all of it are deleted for good. The newer one stays.', () => { void forgetting(ctx, port, [older], () => ctx.run({ type: 'memory.delete', id: older })); }, { label: 'Forget', danger: true }); };
    return h('div', { class: 'memory-set-aside' }, h('p', { class: 'muted' }, 'It took the place of “', revealedValue(words), '”, which the agent isn’t given now.'), h('div', { class: 'action-row' }, button('Bring it back', bring, { variant: 'ghost', disabled: restoring.has(older) }), button('Forget the older one', forget, { variant: 'ghost' })));
}
function editMemory(ctx: AppContext, id: string): void {
    const entry = ctx.state.memory.find((item) => item.id === id);
    const form = h('form', { class: 'stack' }, field('Title', 'title', entry?.title ?? '', { required: true }), textareaField('Note · never include secrets', 'body', entry?.body ?? '', 7), h('button', { class: 'button primary', type: 'submit' }, 'Save note'));
    const ref = ctx.dialogs.open(entry ? 'Edit memory' : 'Add a memory note', form);
    form.addEventListener('submit', (event) => {
        event.preventDefault();
        void ctx.run({ type: 'memory.save', id, title: valueOf(form, 'title'), body: valueOf(form, 'body') }).then((result) => {
            if (result.ok) {
                if (!entry)
                    ctx.ui.memoryFilter = 'memory';
                ref.close();
                ctx.render();
            }
        });
    });
}
