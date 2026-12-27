// What a side chat shares (WO-082): the owner's choice as they open one and
// later, what a change does before they make it, and what a chat kept for
// itself, to forget. Only the owner's own click sets it. Nothing here decides
// what a run is given: Hatchling does, by its own list.
import type { AppContext } from '../../app/context.js';
import type { Chat, CommandResult, DeepReadonly, MemoryEntry } from '../../protocol/models.js';
import type { ChatMemoryView, MemoryDetailsPort } from '../../session/memory.js';
import type { ChatSharing, SideChatsPort } from '../../session/side-chats.js';
import { h } from '../../components/dom.js';
import { forgetWaiting, unlessPressed } from '../../components/press.js';
import { button } from '../../components/ui.js';
import { revealedText, revealedValue } from '../approvals/fields.js';
import { opening } from '../memory/note.js';
import { chatTurn } from './side-chats.js';
/** Each choice, in the owner's words. */
const CHOICES: readonly {
    readonly id: ChatSharing;
    readonly label: string;
    readonly said: string;
}[] = [
    { id: 'shared', label: 'Shared', said: 'Uses what Hatchling remembers. What you write here can be found from your other shared chats.' },
    { id: 'separate', label: 'Separate', said: 'Knows nothing from outside this chat. What you write and what it remembers stay here. Schedules and follow-ups you ask for here answer here, without this chat’s memory.' },
];
/** What the choice doesn't do, said wherever it's made. */
const NOT_FILES = 'This keeps memory apart, not files or the sites you’re signed in to. All chats use the same computer and browser, so a file made in one can be opened in another.';
/** What choosing another does, said before it's done. */
const BECOMES: Readonly<Record<ChatSharing, string>> = {
    separate: 'From your next message, this chat is given nothing from outside it. What other chats have already read here can’t be taken back. What this chat was already given stays in its conversation: start a new conversation to clear that.',
    shared: 'From now on, this chat uses what Hatchling remembers, and what you write here can be found from your other shared chats. The agent starts afresh here: what was said above stays for you to read, and isn’t given to it any more. What was kept here while the chat was separate stays in it.',
};
const STOPS = 'Hatchling is working in this chat. Changing this stops it.';
/** The choice itself: `chosen` at first, and `changed` told of each other one. */
export function sharingChoice(chosen: ChatSharing, changed: (to: ChatSharing) => void = () => undefined): HTMLElement {
    const options = CHOICES.map(({ id, label, said }) => {
        const input = h('input', { type: 'radio', name: 'memory', value: id, checked: id === chosen, 'aria-describedby': `sharing-${id}-said` });
        input.addEventListener('change', () => changed(id));
        return h('label', { class: 'sharing-option' }, input, h('span', {}, h('strong', {}, label), h('span', { class: 'text-small muted', id: `sharing-${id}-said` }, said)));
    });
    return h('fieldset', { class: 'sharing-choice' }, h('legend', {}, 'Memory'), ...options, h('p', { class: 'text-small muted' }, NOT_FILES));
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
/** Beside the name of a chat kept separate: that it is. */
export function separateMark(ctx: Pick<AppContext, 'sideChats'>, chatId: string): HTMLElement | null {
    return isSeparate(ctx, chatId) ? h('span', { class: 'chat-separate' }, 'Separate') : null;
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
    const out: HTMLElement[] = [];
    if (kept.entries.length === 0)
        out.push(h('p', { class: 'muted' }, isApart ? 'Nothing yet. Ask Hatchling to remember something, and it’s kept here.' : 'Nothing. What it remembers is kept for all your chats.'));
    else
        out.push(...(isApart ? [] : [h('p', { class: 'muted' }, 'Not used while this chat is shared.')]), h('ul', { class: 'chat-memory-list' }, ...kept.entries.map(entry => row(entry.body, entry.date, forget(entry)))));
    if (kept.forgotten.length > 0)
        out.push(h('h3', {}, 'Forgotten by the agent'), h('ul', { class: 'chat-memory-list' }, ...kept.forgotten.map(entry => row(entry.body, entry.date, act('Restore', entry.body, go => go(), () => port.restore(entry.id))))));
    return out;
}
/** The chat's own page of it: the choice, what a change does, and what it keeps. It follows the list while it's open: another window may set it too. */
export function chatMemory(ctx: AppContext, chat: DeepReadonly<Pick<Chat, 'id' | 'title'>>): void {
    const chats = ctx.sideChats;
    const shares = (): ChatSharing => chats?.sharing(chat.id) ?? 'separate';
    let now = shares();
    let chosen = now;
    let isChanging = false;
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
    const said = (): void => {
        const isOther = chosen !== now;
        const stops = isOther && chatTurn(ctx, chat.id) !== 'idle';
        change.toggleAttribute('disabled', !isOther || isChanging);
        const words = [...(isOther ? [BECOMES[chosen]] : []), ...(stops ? [STOPS] : [])];
        // The same words put there again would be said again.
        if (shown === words.join(' '))
            return;
        shown = words.join(' ');
        does.replaceChildren(...words.map(one => h('p', {}, one)));
    };
    /** What it is now, by Hatchling, is what's chosen, till the owner chooses again. */
    const holds = (): void => {
        now = shares();
        chosen = now;
        for (const input of body.querySelectorAll<HTMLInputElement>('.sharing-option > input'))
            input.checked = input.value === now;
    };
    const change = button('Change', () => {
        isChanging = true;
        said();
        void chats?.share(chat.id, chosen).then(result => {
            isChanging = false;
            holds();
            said();
            told(result.message, !result.ok);
            read();
            bringTo('.sharing-option > input:checked', change);
        });
    }, { variant: 'primary', id: 'chat-memory-change' });
    const own = h('div', { class: 'stack' });
    const body = h('div', { class: 'stack chat-memory' }, sharingChoice(now, to => { chosen = to; said(); }), does, h('div', { class: 'dialog-actions' }, change), did, refused, h('section', { 'aria-labelledby': 'chat-memory-kept' }, h('h2', { id: 'chat-memory-kept', tabindex: -1 }, 'Kept in this chat'), own));
    const port = ctx.memoryDetails;
    let reading = 0, list: ChatMemoryView | undefined;
    const draw = (): void => {
        if (port === undefined || list === undefined)
            return;
        const had = own.contains(document.activeElement);
        own.replaceChildren(...keptHere(ctx, port, now === 'separate', list, told, again));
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
        const is = chats?.sharing(chat.id) ?? null;
        if (is === null) {
            // Deleted meanwhile: the page says so.
            ref.close();
            return;
        }
        if (is !== now && !isChanging) {
            holds();
            told(`This chat is ${is} now.`, false);
            read();
        }
        said();
    };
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
