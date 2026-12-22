import type { AppContext } from '../../app/context.js';
import { FrameDraw } from '../../app/frame-draw.js';
import { h } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { openGoal } from '../goals/goals.js';
import { inboxResults, showInboxFile } from '../library/live-inbox.js';
import { givenResults, showGivenItem } from '../library/live-library.js';
import { searchWorkspace } from './search-model.js';
import { revealedRun, revealedText } from '../approvals/fields.js';
import type { SearchResult } from './search-model.js';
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
    const body = h('div', { class: 'search-overlay-content' }, h('div', { class: 'search-input-row' }, icon('search', 18), input), heading, list, unsearched, h('p', { class: 'sr-only', id: 'search-instructions' }, 'Use up and down arrows to select a result, Enter to open, and Escape to close.'));
    input.setAttribute('aria-describedby', 'search-instructions');
    const ref = ctx.dialogs.open('Search', body, 'search-dialog');
    const hiddenClose = ref.element.querySelector<HTMLButtonElement>('.dialog-header button');
    if (hiddenClose)
        hiddenClose.hidden = true;
    let results: SearchResult[] = [];
    let selected = 0;
    let drawn = '';
    const activate = (item: SearchResult): void => {
        ref.close();
        switch (item.kind) {
            case 'chat':
                ctx.navigate('chat', item.id);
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
    const select = (index: number): void => {
        selected = index;
        for (const [i, row] of [...list.querySelectorAll<HTMLElement>('[role="option"]')].entries()) {
            row.setAttribute('aria-selected', String(i === selected));
            row.classList.toggle('selected', i === selected);
            if (i === selected) {
                input.setAttribute('aria-activedescendant', row.id);
                row.scrollIntoView({ block: 'nearest' });
            }
        }
    };
    /** Finds the results again. `stay`: the owner did nothing, so what they chose stays chosen, where it is, and nothing new is drawn as nothing. */
    const render = (stay: boolean): void => {
        const found = searchWorkspace(ctx.state, input.value, ctx.ui.recentChatIds, [...givenResults(ctx.agentFiles), ...inboxResults(ctx.inbox)]);
        const words = input.value.trim() ? unsearchedWords(ctx) : '';
        const now = JSON.stringify([found, words]);
        if (stay && now === drawn)
            return;
        drawn = now;
        const chosen = stay ? results[selected] : undefined;
        const at = (list.querySelectorAll<HTMLElement>('[role="option"]')[selected]?.offsetTop ?? 0) - list.scrollTop;
        const again = chosen === undefined ? 0 : found.findIndex((item) => item.kind === chosen.kind && item.id === chosen.id);
        // The one chosen may be gone: then the one in its place.
        selected = again >= 0 ? again : Math.min(selected, Math.max(0, found.length - 1));
        results = found;
        if (unsearched.textContent !== words)
            unsearched.textContent = words;
        heading.textContent = input.value.trim() ? 'Results' : 'Recents';
        list.replaceChildren();
        for (const [index, item] of results.entries()) {
            const row = searchRow(item, index, index === selected);
            row.addEventListener('click', () => activate(item));
            row.addEventListener('pointermove', () => select(index));
            list.append(row);
        }
        if (results.length)
            input.setAttribute('aria-activedescendant', `search-option-${selected}`);
        else {
            input.removeAttribute('aria-activedescendant');
            list.append(h('p', { class: 'search-empty', role: 'status' }, `No results for “${input.value.trim()}”`));
        }
        if (stay)
            list.scrollTop = (list.querySelectorAll<HTMLElement>('[role="option"]')[selected]?.offsetTop ?? 0) - at;
    };
    // What's listed or said while it's open is found too, once a frame, and never under a press.
    const frame = new FrameDraw(() => render(true), window);
    const unsubscribe = ctx.adapter.subscribe(frame.soon);
    ref.element.addEventListener('pointerdown', frame.hold);
    window.addEventListener('pointerup', frame.release);
    window.addEventListener('pointercancel', frame.release);
    ref.element.addEventListener('close', () => {
        unsubscribe();
        frame.cancel();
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
/**
 * What the search couldn't look through, as Hatchling's list of it wasn't
 * read, and what it looked through only as last read; empty when all is as
 * Hatchling has it. A list there is none of isn't named.
 */
export function unsearchedWords(ctx: Pick<AppContext, 'agentFiles' | 'inbox' | 'goals' | 'memoryDetails' | 'delivery' | 'state'>): string {
    const connected = ctx.delivery.connection.kind === 'ready';
    const missing: string[] = [];
    const older: string[] = [];
    const look = (name: string, read: boolean, some: boolean): void => {
        if (!read && !some)
            missing.push(name);
        else if (!read || !connected)
            older.push(name);
    };
    look('your chats', connected && ctx.state.chats.every((chat) => chat.archived || ctx.delivery.history(chat.id).phase === 'ready'), ctx.state.messages.length > 0);
    if (ctx.agentFiles)
        look('files the agent gave you', ctx.agentFiles.current().kind === 'read', false);
    if (ctx.inbox)
        look('files you gave the agent', ctx.inbox.current().kind === 'read', false);
    if (ctx.goals && ctx.goals.listed() !== 'off')
        look('your goals', ctx.goals.listed() === 'read', ctx.state.goals.length > 0);
    if (ctx.memoryDetails && ctx.memoryDetails.listed() !== 'off')
        look('your memory', ctx.memoryDetails.listed() === 'read', ctx.state.memory.length > 0);
    return [
        ...(missing.length ? [`Not searched, as Hatchling hasn’t listed them: ${named(missing)}.`] : []),
        ...(older.length ? [`Searched as last read, so newer ones may be missing: ${named(older)}.`] : []),
    ].join(' ');
}
/** `names` as a sentence lists them. */
function named(names: readonly string[]): string {
    return names.length < 2 ? names.join('') : `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`;
}
/**
 * A result's row. A memory's words are the agent's too, and so is the name
 * of what it gave: each hidden character in them shows as its code point,
 * and is read aloud as one.
 */
export function searchRow(item: SearchResult, index: number, selected: boolean): HTMLElement {
    const revealed = item.kind === 'memory' || item.kind === 'given' || item.kind === 'inbox';
    return h('button', { type: 'button', role: 'option', id: `search-option-${index}`, 'aria-label': revealed ? revealedText(item.title) : item.title, 'aria-description': `${revealed ? revealedText(item.preview) : item.preview} ${item.time}`, tabindex: -1, 'aria-selected': String(selected), class: `search-result ${selected ? 'selected' : ''}` }, h('span', { class: 'search-result-icon' }, icon(item.icon, 18)), h('span', { class: 'search-result-copy' }, h('strong', {}, revealed ? revealedRun(item.title) : item.title), h('span', { class: 'search-result-summary' }, h('span', {}, revealed ? revealedRun(item.preview) : item.preview), h('time', {}, item.time ? `· ${item.time}` : ''))));
}
