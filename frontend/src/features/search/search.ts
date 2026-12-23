import type { AppContext } from '../../app/context.js';
import { FrameDraw } from '../../app/frame-draw.js';
import { h } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { openGoal } from '../goals/goals.js';
import { inboxResults, showInboxFile } from '../library/live-inbox.js';
import { givenResults, showGivenItem } from '../library/live-library.js';
import { listedResults, resultKey, searchedWords, searchWorkspace } from './search-model.js';
import { revealedRun, revealedText } from '../approvals/fields.js';
import type { SearchedList, SearchResult } from './search-model.js';
/** Search is a modal over the current workspace, not a navigation destination. */
export function openSearch(ctx: AppContext): void {
    if (document.querySelector('.search-dialog')) {
        document.getElementById('workspace-search')?.focus();
        return;
    }
    const input = h('input', { id: 'workspace-search', type: 'text', placeholder: 'Search', 'aria-label': 'Search workspace', role: 'combobox', 'aria-autocomplete': 'list', 'aria-controls': 'workspace-search-results', 'aria-expanded': 'true', autocomplete: 'off', autofocus: true });
    const list = h('div', { class: 'search-results', id: 'workspace-search-results', role: 'listbox', 'aria-label': 'Search results' });
    const heading = h('h3', { class: 'search-section-label' }, 'Recents');
    const unsearched = h('p', { class: 'search-unsearched', role: 'status' });
    const empty = h('p', { class: 'search-empty', role: 'status' });
    const body = h('div', { class: 'search-overlay-content' }, h('div', { class: 'search-input-row' }, icon('search', 18), input), heading, empty, list, unsearched, h('p', { class: 'sr-only', id: 'search-instructions' }, 'Use up and down arrows to select a result, Enter to open, and Escape to close.'));
    input.setAttribute('aria-describedby', 'search-instructions');
    const ref = ctx.dialogs.open('Search', body, 'search-dialog');
    const hiddenClose = ref.element.querySelector<HTMLButtonElement>('.dialog-header button');
    if (hiddenClose)
        hiddenClose.hidden = true;
    let results: SearchResult[] = [];
    let selected = 0;
    /** Each result's row by what it's known by, and what the row was drawn from: one that's the same is left as it is. */
    let rows = new Map<string, {
        readonly from: string;
        readonly row: HTMLElement;
    }>();
    /** The number in each row's id: a result's own for as long as the search is open, wherever its row is. */
    const numbers = new Map<string, number>();
    const activate = (item: SearchResult): void => {
        ref.close();
        switch (item.kind) {
            case 'chat':
                ctx.navigate('chat', item.id);
                // To the words that were found, however far up they are.
                if (item.message !== undefined) {
                    const row = ctx.showMessage(item.message);
                    row?.scrollIntoView({ block: 'center', behavior: 'instant' });
                    row?.focus({ preventScroll: true });
                }
                break;
            case 'artifact':
                ctx.openArtifact(item.id);
                break;
            case 'goal':
                openGoal(ctx, item.id);
                break;
            case 'memory': {
                const memory = ctx.state.memory.find((entry) => entry.id === item.id);
                if (memory)
                    ctx.ui.memoryFilter = memory.kind;
                // It may be of another kind than those the page last listed.
                ctx.ui.keptFilter = 'all';
                ctx.navigate('memory');
                break;
            }
            case 'given':
                showGivenItem(ctx, item.id);
                break;
            case 'inbox':
                showInboxFile(ctx, item.id);
                break;
        }
    };
    const rowOf = (item: SearchResult | undefined): HTMLElement | undefined => item && rows.get(resultKey(item))?.row;
    /** Says which row is chosen, on those alone where that's news. */
    const mark = (): void => {
        const chosen = rowOf(results[selected]);
        for (const { row } of rows.values()) {
            if (row.getAttribute('aria-selected') !== String(row === chosen)) {
                row.setAttribute('aria-selected', String(row === chosen));
                row.classList.toggle('selected', row === chosen);
            }
        }
        if (!chosen)
            input.removeAttribute('aria-activedescendant');
        else if (input.getAttribute('aria-activedescendant') !== chosen.id)
            input.setAttribute('aria-activedescendant', chosen.id);
    };
    const select = (index: number): void => {
        selected = index;
        mark();
        rowOf(results[selected])?.scrollIntoView({ block: 'nearest' });
    };
    const rowFor = (item: SearchResult): HTMLElement => {
        const key = resultKey(item);
        const number = numbers.get(key) ?? numbers.size;
        numbers.set(key, number);
        const row = searchRow(item, number, false);
        row.addEventListener('click', () => activate(item));
        row.addEventListener('pointermove', () => select(results.findIndex((each) => resultKey(each) === key)));
        return row;
    };
    /** How far down the list `row` is: both are placed in the dialog. */
    const down = (row: HTMLElement): number => row.offsetTop - list.offsetTop;
    /** The row the owner is looking at, that the others move around: the one chosen, or the first in sight. */
    const inSight = (): string | undefined => {
        const seen = results.map(resultKey).filter((key) => {
            const row = rows.get(key)?.row;
            return row !== undefined && down(row) + row.offsetHeight > list.scrollTop && down(row) < list.scrollTop + list.clientHeight;
        });
        const chosen = results[selected];
        return chosen && seen.includes(resultKey(chosen)) ? resultKey(chosen) : seen[0];
    };
    /** Finds the results again. `stay`: the owner did nothing, so what they chose stays chosen, and what they look at stays where it is. */
    const render = (stay: boolean): void => {
        const query = input.value.trim();
        const all = searchWorkspace(ctx.state, query, ctx.ui.recentChatIds, [...givenResults(ctx.agentFiles), ...inboxResults(ctx.inbox)], (chatId) => ctx.delivery.standing(chatId));
        const chosen = stay ? results[selected] : undefined;
        const { listed, more } = listedResults(all, chosen);
        const again = chosen ? listed.findIndex((item) => resultKey(item) === resultKey(chosen)) : 0;
        const looking = inSight() ?? '';
        const seen = rows.get(looking)?.row;
        const [top, tall] = [list.scrollTop, list.clientHeight];
        const was = seen ? down(seen) : 0;
        // The one chosen may be gone: then the one in its place.
        selected = again >= 0 ? again : Math.min(selected, Math.max(0, listed.length - 1));
        results = listed;
        const next: typeof rows = new Map();
        for (const item of listed) {
            const from = JSON.stringify(item);
            const drawn = rows.get(resultKey(item));
            next.set(resultKey(item), drawn?.from === from ? drawn : { from, row: rowFor(item) });
        }
        rows = next;
        say(heading, query ? 'Results' : 'Recents');
        say(empty, listed.length ? '' : query ? `No results for “${query}”` : 'No recent chats.');
        say(unsearched, query ? searchedWords(searchedLists(ctx), { found: listed.length > 0, more }) : '');
        const inList = list.contains(document.activeElement);
        place(list, [...rows.values()].map(({ row }) => row));
        // A list with nothing in it isn't one to go into.
        list.hidden = listed.length === 0;
        input.setAttribute('aria-expanded', String(!list.hidden));
        mark();
        // The keyboard is the input's: a row that went with it would leave it nowhere.
        if (inList)
            input.focus({ preventScroll: true });
        const now = rows.get(looking)?.row;
        list.scrollTop = !stay ? 0 : now ? top + down(now) - was : top;
        // What's said under a list can make it shorter: the one chosen is still in sight.
        if (chosen && looking === resultKey(chosen) && list.clientHeight < tall)
            now?.scrollIntoView({ block: 'nearest' });
    };
    // What the app is told of while it's open is found too, and so is a change
    // of the connection: once a frame, and never under a press, for a second
    // at most, as the page itself. Goals and files given elsewhere are never
    // told of, so those lists are asked for again as it opens.
    const frame = new FrameDraw(() => render(true), window);
    const told = [ctx.adapter.subscribe(frame.soon), ctx.delivery.subscribe(frame.soon)];
    void ctx.goals?.opened();
    void ctx.inbox?.opened();
    let pressTimer = 0;
    const pressed = (): void => {
        frame.hold();
        window.clearTimeout(pressTimer);
        pressTimer = window.setTimeout(frame.release, 1000);
    };
    // A press on a row leaves the keyboard in the input.
    list.addEventListener('mousedown', (event) => event.preventDefault());
    ref.element.addEventListener('pointerdown', pressed);
    window.addEventListener('pointerup', frame.release);
    window.addEventListener('pointercancel', frame.release);
    ref.element.addEventListener('close', () => {
        for (const stop of told)
            stop();
        frame.cancel();
        window.clearTimeout(pressTimer);
        window.removeEventListener('pointerup', frame.release);
        window.removeEventListener('pointercancel', frame.release);
    }, { once: true });
    input.addEventListener('input', () => render(false));
    input.addEventListener('keydown', (event) => {
        if (['ArrowDown', 'ArrowUp'].includes(event.key)) {
            event.preventDefault();
            if (results.length)
                select((selected + (event.key === 'ArrowDown' ? 1 : -1) + results.length) % results.length);
        }
        if (event.key === 'Enter') {
            event.preventDefault();
            const item = results[selected];
            if (item)
                activate(item);
        }
    });
    render(false);
    input.focus({ preventScroll: true });
}
/** Sets `node`'s words when they're others, so the same ones aren't read aloud again. */
function say(node: HTMLElement, words: string): void {
    if (node.textContent !== words)
        node.textContent = words;
}
/** Makes `rows` all there is in `list`, moving none that's in its place already. */
function place(list: HTMLElement, rows: readonly HTMLElement[]): void {
    for (const old of [...list.children])
        if (!rows.some((row) => row === old))
            old.remove();
    for (const [index, row] of rows.entries())
        if (list.children[index] !== row)
            list.insertBefore(row, list.children[index] ?? null);
}
/** What the search looks through now, but a list there is none of. */
export function searchedLists(ctx: Pick<AppContext, 'agentFiles' | 'inbox' | 'goals' | 'memoryDetails' | 'delivery' | 'state'>): SearchedList[] {
    const { agentFiles, inbox, goals, memoryDetails, delivery, state } = ctx;
    const connected = delivery.connection.kind === 'ready';
    // Connected to Hatchling, nothing says when every message it keeps has
    // come, nor that it kept them all: chats are never said to be read whole.
    const chats = state.mode === 'live' ? 'part' : state.chats.every((chat) => chat.archived || delivery.history(chat.id).phase === 'ready');
    const read = (kind: string, fresh: boolean): boolean => connected && fresh && kind === 'read';
    return [
        { name: 'your chats', read: connected && chats, some: state.messages.length > 0 },
        ...(agentFiles ? [{ name: 'files the agent gave you', read: read(agentFiles.current().kind, agentFiles.fresh()), some: agentFiles.current().kind === 'read' }] : []),
        ...(inbox ? [{ name: 'files you gave the agent', read: read(inbox.current().kind, inbox.fresh()), some: inbox.current().kind === 'read' }] : []),
        ...(goals && goals.listed() !== 'off' ? [{ name: 'your goals', read: read(goals.listed(), goals.fresh()), some: goals.listed() === 'read' || state.goals.length > 0 }] : []),
        ...(memoryDetails && memoryDetails.listed() !== 'off' ? [{ name: 'your memory', read: read(memoryDetails.listed(), memoryDetails.fresh()), some: memoryDetails.listed() === 'read' || state.memory.length > 0 }] : []),
    ];
}
/**
 * A result's row. A memory's words are the agent's too, and so is the name
 * of what it gave: each hidden character in them shows as its code point,
 * and is read aloud as one. `number` is the row's own among the search's.
 */
export function searchRow(item: SearchResult, number: number, selected: boolean): HTMLElement {
    const revealed = item.kind === 'memory' || item.kind === 'given' || item.kind === 'inbox';
    return h('button', { type: 'button', role: 'option', id: `search-option-${number}`, 'aria-label': revealed ? revealedText(item.title) : item.title, 'aria-description': `${revealed ? revealedText(item.preview) : item.preview} ${item.time}`, tabindex: -1, 'aria-selected': String(selected), class: `search-result ${selected ? 'selected' : ''}` }, h('span', { class: 'search-result-icon' }, icon(item.icon, 18)), h('span', { class: 'search-result-copy' }, h('strong', {}, revealed ? revealedRun(item.title) : item.title), h('span', { class: 'search-result-summary' }, h('span', {}, revealed ? revealedRun(item.preview) : item.preview), h('time', {}, item.time ? `· ${item.time}` : ''))));
}
