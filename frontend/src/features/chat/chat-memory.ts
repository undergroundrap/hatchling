// What a side chat shares (WO-082): the owner's choice as they open one and
// later, what else one kept separate may use (#1494), what a change does
// before they make it, and what a chat kept for itself, to forget. Only the owner's own click sets it. Nothing here decides
// what a run is given: Hatchling does, by its own list.
import type { AppContext } from '../../app/context.js';
import type { Chat, CommandResult, DeepReadonly, MemoryEntry } from '../../protocol/models.js';
import { unreadableSaid } from '../../session/memory.js';
import type { ChatMemoryView, ForgottenEntry, MemoryDetailsPort } from '../../session/memory.js';
import { inWords, SHARED_CHATS, type ChatSharing, type SideChatsPort } from '../../session/side-chats.js';
import { h } from '../../components/dom.js';
import { forgetWaiting, unlessPressed } from '../../components/press.js';
import { button } from '../../components/ui.js';
import { revealedText, revealedValue } from '../approvals/fields.js';
import { opening } from '../memory/note.js';
import { pickList } from './chat-picks.js';
import { chatTurn } from './side-chats.js';
/** What the owner chooses: one kept separate may also use what they tick (#1494). */
type Choice = ChatSharing | 'uses';
/** Each choice, in the owner's words. */
const CHOICES: readonly {
    readonly id: Choice;
    readonly label: string;
    readonly said: string;
}[] = [
    { id: 'shared', label: 'Shared', said: 'Uses what Hatchling remembers. What you write here can be found from your other shared chats.' },
    { id: 'separate', label: 'Separate', said: 'Knows nothing from outside this chat. What you write and what it remembers stay here. Schedules and follow-ups you ask for here answer here, without this chat’s memory.' },
];
const USES = { id: 'uses', label: 'Separate, but may use…', said: 'Kept apart like a separate chat, and can look in the chats you tick. It only reads there: what it learns here stays here.' } as const;
/** What the choice doesn't do, said wherever it's made. */
const NOT_FILES = 'This keeps memory apart, not files or the sites you’re signed in to. All chats use the same computer and browser, so a file made in one can be opened in another.';
/** What choosing another does, said before it's done. */
const BECOMES: Readonly<Record<Choice, string>> = {
    uses: 'From your next message, this chat is given only what’s kept in it and what’s ticked. What other chats have already read here can’t be taken back. What this chat was already given stays in its conversation: start a new conversation to clear that.',
    separate: 'From your next message, this chat is given nothing from outside it. What other chats have already read here can’t be taken back. What this chat was already given stays in its conversation: start a new conversation to clear that.',
    shared: 'From now on, this chat uses what Hatchling remembers, and what you write here can be found from your other shared chats. The agent starts afresh here: what was said above stays for you to read, and isn’t given to it any more. What was kept here while the chat was separate stays in it.',
};
/** Of a chat that's separate already, and what it may use changes. */
const MAY_USE = 'From your next message, this chat may use what’s ticked.';
const USES_NONE = 'From your next message, this chat uses no other chat.';
const TAKEN = 'What it already read in what you took away stays in its conversation: start a new conversation to clear that. What it remembered from there stays in it too.';
const NONE_TICKED = 'Nothing is ticked, so this is the same as Separate.';
/** The answer was lost, and the list says since that nothing came of it. */
const NOT_CHANGED = 'Hatchling is connected again, and this wasn’t changed. You can try again.';
/** What it is now, as another window set it. */
const IS: Readonly<Record<Choice, string>> = {
    shared: 'This chat is shared now.',
    separate: 'This chat is separate now.',
    uses: 'This chat is separate now, and may use what’s ticked.',
};
const STOPS = 'Hatchling is working in this chat. Changing this stops it.';
/** The choice itself: `chosen` at first, and `changed` told of each other one. With `uses`, the list of what else it may use, that's one of them. */
export function sharingChoice(chosen: Choice, changed: (to: Choice) => void = () => undefined, uses?: HTMLElement): HTMLElement {
    const options = [...CHOICES, ...(uses === undefined ? [] : [USES])].map(({ id, label, said }) => {
        const input = h('input', { type: 'radio', name: 'memory', value: id, checked: id === chosen, 'aria-describedby': `sharing-${id}-said` });
        input.addEventListener('change', () => changed(id));
        return h('label', { class: 'sharing-option' }, input, h('span', {}, h('strong', {}, label), h('span', { class: 'text-small muted', id: `sharing-${id}-said` }, said)));
    });
    return h('fieldset', { class: 'sharing-choice' }, h('legend', {}, 'Memory'), ...options, uses, h('p', { class: 'text-small muted' }, NOT_FILES));
}
/** The choice made in `form`. */
export function sharingOf(form: HTMLFormElement): ChatSharing {
    return new FormData(form).get('memory') === 'separate' ? 'separate' : 'shared';
}
/** Opens a side chat that shares `memory`. What came of it is said as a command's is. */
export async function openChat(port: SideChatsPort, title: string, memory: ChatSharing, told: (message: string) => void, failed: (why: string) => void): Promise<CommandResult> {
    const result = await port.open(title, memory);
    (result.ok ? told : failed)(result.message);
    return result;
}
/** Whether the chat `chatId` is kept separate. */
export function isSeparate(ctx: Pick<AppContext, 'sideChats'>, chatId: string): boolean {
    return ctx.sideChats?.sharing(chatId) === 'separate';
}
/** What's said beside the name of one that may use others: only one kept separate can. */
export const USES_OTHERS = 'Uses others';
/** Whether the chat `chatId` may use others. */
export function usesOthers(ctx: Pick<AppContext, 'sideChats'>, chatId: string): boolean {
    return isSeparate(ctx, chatId) && ctx.sideChats?.uses(chatId).length !== 0;
}
/** The way to a chat's memory, by what it is. */
export function memoryButton(ctx: AppContext, chat: DeepReadonly<Pick<Chat, 'id' | 'title'>>, label: string, id: string): HTMLElement {
    const control = button(label, () => chatMemory(ctx, chat), { variant: 'link', id, className: 'chat-separate' });
    control.setAttribute('aria-label', `${label}: memory in “${chat.title}”`);
    return control;
}
/** Beside the name of a chat kept separate: that it is, or that it uses others and the way to which. */
export function separateMark(ctx: AppContext, chat: DeepReadonly<Pick<Chat, 'id' | 'title'>>): HTMLElement | null {
    if (usesOthers(ctx, chat.id))
        return memoryButton(ctx, chat, USES_OTHERS, `chat-uses-${encodeURIComponent(chat.id)}`);
    return isSeparate(ctx, chat.id) ? h('span', { class: 'chat-separate' }, 'Separate') : null;
}
/** What came of something is said here, in the dialog: nothing over the page is seen or heard behind it. */
type Told = (message: string, isRefused: boolean) => void;
/** What a chat keeps for itself, each to forget; or that it couldn't be read. */
function keptHere(ctx: AppContext, port: MemoryDetailsPort, isApart: boolean, kept: ChatMemoryView, told: Told, again: () => void): HTMLElement[] {
    if (kept.kind !== 'read')
        return [h('p', { class: 'notice muted', role: 'status' }, kept.kind === 'off' ? 'Hatchling keeps no memory on this install.' : 'Hatchling couldn’t read what’s kept in this chat.'), ...(kept.kind === 'failed' ? [button('Try again', again, { variant: 'link', id: 'chat-memory-retry' })] : [])];
    const act = (label: string, body: string, ask: (go: () => void) => void, does: () => Promise<CommandResult>): HTMLElement => {
        const control = button(label, () => ask(() => {
            control.setAttribute('disabled', '');
            void does().then(result => {
                told(result.message, !result.ok);
                again();
            });
        }), { variant: 'ghost' });
        control.setAttribute('aria-label', `${label}: ${revealedText(body)}`);
        return control;
    };
    const row = (body: string, date: string, control: HTMLElement): HTMLElement => h('li', { class: 'chat-memory-entry' }, h('div', {}, h('p', {}, revealedValue(body)), h('span', { class: 'tiny muted' }, date)), control);
    const forget = (entry: MemoryEntry): HTMLElement => act('Forget', entry.body, go => ctx.dialogs.confirm(`Forget “${opening(entry.body)}”?`, 'The agent isn’t given it here from your next message on, and your messages that say all of it are deleted for good, in every chat. This can’t be undone.', go, { label: 'Forget', danger: true }), () => ctx.run({ type: 'memory.delete', id: entry.id }, true, () => undefined));
    const forgottenHere = (forgotten: readonly ForgottenEntry[]): HTMLElement[] => forgotten.length === 0 ? [] : [h('h3', {}, 'Forgotten by the agent'), h('ul', { class: 'chat-memory-list' }, ...forgotten.map(entry => row(entry.body, entry.date, act('Restore', entry.body, go => go(), () => port.restore(entry.id)))))];
    const unreadable = unreadableSaid(kept.unreadable);
    const out: HTMLElement[] = unreadable === null ? [] : [h('p', { class: 'notice' }, unreadable)];
    if (kept.entries.length === 0 && unreadable !== null)
        return [...out, ...forgottenHere(kept.forgotten)];
    if (kept.entries.length === 0)
        out.push(h('p', { class: 'muted' }, isApart ? 'Nothing yet. Ask Hatchling to remember something, and it’s kept here.' : 'Nothing. What it remembers is kept for all your chats.'));
    else
        out.push(...(isApart ? [] : [h('p', { class: 'muted' }, 'Not used while this chat is shared.')]), h('ul', { class: 'chat-memory-list' }, ...kept.entries.map(entry => row(entry.body, entry.date, forget(entry)))));
    return [...out, ...forgottenHere(kept.forgotten)];
}
/** The chat's own page of it: the choice, what a change does, and what it keeps. It follows the list while it's open: another window may set it too. */
export function chatMemory(ctx: AppContext, chat: DeepReadonly<Pick<Chat, 'id' | 'title'>>): void {
    const chats = ctx.sideChats;
    /** What it is by Hatchling's list. */
    const is = (): {
        readonly choice: Choice;
        readonly uses: readonly string[];
    } => {
        const uses = isSeparate(ctx, chat.id) ? chats?.uses(chat.id) ?? [] : [];
        return { choice: uses.length > 0 ? 'uses' : chats?.sharing(chat.id) ?? 'separate', uses };
    };
    let now = is();
    let chosen = now.choice;
    const ticked = new Set(now.uses);
    let isChanging = false, isUnsure = false;
    /** What the choice comes to: with nothing ticked, it's a separate chat like any other. */
    const comesTo = (): Choice => chosen === 'uses' && ticked.size === 0 ? 'separate' : chosen;
    const isTicked = (uses: readonly string[]): boolean => uses.length === ticked.size && uses.every(id => ticked.has(id));
    const called = (ids: readonly string[] = []): string => inWords(ids.filter(id => id !== chat.id).map(id => chats?.called(id) ?? ''));
    // Both are there from the start, or what comes in them isn't heard.
    const did = h('div', { role: 'status' }), refused = h('div', { role: 'alert' });
    const told: Told = (message, isRefused) => {
        if (!body.isConnected) {
            ctx.toast(message, isRefused);
            return;
        }
        for (const place of [did, refused])
            place.replaceChildren(...(place === (isRefused ? refused : did) ? [h('p', { class: 'notice text-small' }, message)] : []));
    };
    /** The keyboard is brought to `place`, when what it was on is gone or can't be pressed any more: not from anything else the owner went on to. */
    const bringTo = (place: string, ...gone: readonly Element[]): void => {
        const { activeElement } = document;
        if (body.isConnected && (activeElement === null || activeElement === document.body || gone.some(one => one.contains(activeElement))))
            body.querySelector<HTMLElement>(place)?.focus();
    };
    const does = h('div', { class: 'stack', role: 'status' });
    let shown = '';
    /** The chat that uses this one, in words: one kept separate that's used can't use others. */
    const usedBy = (): string => now.choice === 'separate' ? called(chats?.usedBy(chat.id)) : '';
    /** What changing it to what's chosen does. */
    const becomes = (): string[] => {
        const to = comesTo();
        if (to === 'shared') {
            const by = called(chats?.usedBy(SHARED_CHATS));
            return [BECOMES.shared, ...(by === '' ? [] : [`You let ${by} use your shared chats, so what you write here can be found there too.`])];
        }
        if (now.choice === 'shared') {
            const by = called(chats?.usedBy(chat.id));
            return [BECOMES[to], ...(by === '' ? [] : [`You let ${by} use this chat, and that ends. ${to === 'uses' ? 'A chat that uses others can’t be used by one.' : 'You can tick this chat there again.'}`])];
        }
        const isLess = to === 'separate' || now.uses.some(id => !ticked.has(id));
        return [to === 'uses' ? MAY_USE : USES_NONE, ...(isLess ? [TAKEN] : [])];
    };
    const said = (): void => {
        // The keyboard isn't left in a list that's put away.
        if (chosen !== 'uses' && picks.element.contains(document.activeElement))
            body.querySelector<HTMLElement>('.sharing-option > input[type=radio]:checked')?.focus();
        picks.element.hidden = chosen !== 'uses';
        const by = usedBy();
        const uses = body.querySelector<HTMLInputElement>('.sharing-option > input[value=uses]');
        if (uses)
            uses.disabled = by !== '';
        const why = body.querySelector('#sharing-uses-said');
        const reason = by === '' ? USES.said : `You let ${by} use this chat, so it can’t use others itself. Take the tick away there first.`;
        if (why && why.textContent !== reason)
            why.textContent = reason;
        const to = comesTo();
        const isOther = to !== now.choice || (to === 'uses' && !isTicked(now.uses));
        const stops = isOther && chatTurn(ctx, chat.id) !== 'idle';
        change.toggleAttribute('disabled', !isOther || isChanging);
        const words = [...(chosen !== to ? [NONE_TICKED] : []), ...(isOther ? becomes() : []), ...(stops ? [STOPS] : [])];
        // The same words put there again would be said again.
        if (shown === words.join(' '))
            return;
        shown = words.join(' ');
        does.replaceChildren(...words.map(one => h('p', {}, one)));
    };
    /** What it is now, by Hatchling, is what's chosen, till the owner chooses again. */
    const holds = (): void => {
        now = is();
        chosen = now.choice;
        ticked.clear();
        for (const id of now.uses)
            ticked.add(id);
        picks.draw();
        for (const input of body.querySelectorAll<HTMLInputElement>('.sharing-option > input[type=radio]'))
            input.checked = input.value === chosen;
    };
    const change = button('Change', () => {
        isChanging = true;
        said();
        const to = comesTo();
        void chats?.share(chat.id, to === 'shared' ? 'shared' : 'separate', to === 'uses' ? [...ticked] : []).then(result => {
            isChanging = false;
            isUnsure = !result.ok && chats.isUnsure(chat.id);
            // Ticks that weren't kept stay as they were made: the owner may have to change one of them, not make all of them again.
            const isKept = result.ok || to !== 'uses' || chats.sharing(chat.id) === null;
            if (isKept)
                holds();
            else
                now = is();
            said();
            told(result.message, !result.ok);
            read();
            bringTo(isKept ? '.sharing-option > input[type=radio]:checked' : '#chat-memory-change', change);
            // What came of it is in sight then: with the list of chats, it's far below the choice.
            body.querySelector('[role] > .notice')?.scrollIntoView({ block: 'nearest' });
        });
    }, { variant: 'primary', id: 'chat-memory-change' });
    const picks = pickList(ctx, chat.id, ticked, () => { said(); });
    const own = h('div', { class: 'stack' });
    const body = h('div', { class: 'stack chat-memory' }, sharingChoice(chosen, to => { chosen = to; said(); }, picks.element), does, h('div', { class: 'dialog-actions' }, change), did, refused, h('section', { 'aria-labelledby': 'chat-memory-kept' }, h('h2', { id: 'chat-memory-kept', tabindex: -1 }, 'Kept in this chat'), own));
    const port = ctx.memoryDetails;
    let reading = 0, list: ChatMemoryView | undefined;
    const draw = (): void => {
        if (port === undefined || list === undefined)
            return;
        const had = own.contains(document.activeElement);
        own.replaceChildren(...keptHere(ctx, port, now.choice !== 'shared', list, told, again));
        if (had)
            body.querySelector<HTMLElement>('#chat-memory-kept')?.focus();
    };
    const read = (): void => {
        const mine = ++reading;
        void port?.ofChat(chat.id).then(kept => {
            // One asked for since says it as it is now.
            if (mine !== reading)
                return;
            list = kept;
            unlessPressed(draw);
        });
    };
    /** After a press on something in the list, which goes with it. */
    const again = (): void => {
        bringTo('#chat-memory-kept', own);
        read();
    };
    const follow = (): void => {
        if ((chats?.sharing(chat.id) ?? null) === null) {
            // Deleted meanwhile: the page says so.
            ref.close();
            return;
        }
        const { choice, uses } = is();
        if (!isChanging && (choice !== now.choice || uses.length !== now.uses.length || uses.some(id => !now.uses.includes(id)))) {
            const wasUsing = now.choice === 'uses' && choice === 'uses';
            holds();
            told(wasUsing ? 'What this chat may use was changed.' : IS[choice], false);
            isUnsure = false;
            read();
        }
        if (isUnsure && !isChanging && chats?.isUnsure(chat.id) === false) {
            isUnsure = false;
            told(NOT_CHANGED, true);
            read();
        }
        const lost = picks.draw();
        // Ticked here, and not kept yet: only here can it be said why it went.
        if (lost.length > 0)
            told(`${inWords(lost.map(name => `“${name}”`))} can’t be used any more, so the tick is gone.`, true);
        // Another was let use this one: it can't use any then, and says why.
        if (chosen === 'uses' && !isChanging && usedBy() !== '')
            holds();
        said();
    };
    picks.draw();
    said();
    own.append(h('p', { class: 'muted', role: 'status' }, 'Getting what’s kept here.'));
    const ref = ctx.dialogs.open(`Memory in “${chat.title}”`, body);
    const unsubscribe = ctx.adapter.subscribe(() => { unlessPressed(follow); });
    ref.element.addEventListener('close', () => { unsubscribe(); forgetWaiting(follow); forgetWaiting(draw); }, { once: true });
    read();
}
/** On the Memory page: the side chats that keep something of their own, each the way to it. None when none does. */
export function chatsKeeping(ctx: AppContext): HTMLElement | null {
    const ids = ctx.memoryDetails?.inChats() ?? [];
    if (ids.length === 0)
        return null;
    const chats = ctx.state.chats.filter(chat => ids.includes(chat.id));
    // Its list may come after this one: then it's drawn again.
    if (chats.length === 0)
        return null;
    return h('p', { class: 'muted chats-keeping' }, 'Kept in a chat of its own, and not listed here: ', ...chats.map(chat => button(chat.title, () => chatMemory(ctx, chat), { variant: 'link', id: `chat-keeps-${chat.id}` })));
}
