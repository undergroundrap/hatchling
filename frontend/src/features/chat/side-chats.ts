// The owner's side chats as the app shows them, connected to Hatchling
// (WO-078): what each does, the chat a message waits for, what only the main
// chat takes, and one that isn't there any more. The demo has no port for
// them, and shows its own as it did. A chat's name is the owner's text, and
// only ever that.
import type { AppContext } from '../../app/context.js';
import type { TurnState } from '../../protocol/models.js';
import { calledChat, inWords, type AnswersHere, type MissedRun } from '../../session/side-chats.js';
import type { TaskApproval } from '../../session/task-approvals.js';
import { h } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { skeletonContent } from '../../components/skeleton.js';
import { onlyWhenMeant } from '../../components/settled.js';
import { button } from '../../components/ui.js';
import { reviewInChat } from '../approvals/surfaces.js';
const MAIN = 'main';
type Chats = Pick<AppContext, 'state' | 'sideChats'>;
/** What the agent does in the chat `chatId`: in the demo, where one thing goes on at a time, what it does at all. */
export function chatTurn(ctx: Chats, chatId: string): TurnState {
    return ctx.sideChats?.turn(chatId) ?? ctx.state.turn;
}
/** What went on in the chat `chatId` as the connection to Hatchling ended, and can't be seen from here (#1497). */
export function missedRun(ctx: Chats, chatId: string): MissedRun | null {
    return ctx.sideChats?.missed(chatId) ?? null;
}
/** The line for that: what was so as the connection ended, and that nothing was heard since, never that it goes on. */
export function missedWords(ctx: AppContext, chatId: string, { waitedFor, at }: MissedRun): string {
    const isAsking = ctx.usage?.isAsking(chatId) === true;
    const was = waitedFor !== null ? `Your message was waiting for the agent to finish in ${chatName(ctx, waitedFor)} when the connection ended` : isAsking ? 'Hatchling was waiting for your answer when the connection ended' : 'Hatchling was working when the connection ended';
    if (at === 'back')
        return waitedFor !== null ? `${was}. Nothing was heard of it since.` : isAsking ? `${was}, and hasn’t gone on since.` : `${was}, and hasn’t said since that it’s done.`;
    return `${was}. ${waitedFor === null && isAsking ? 'You can answer' : 'You’ll see what came of it'} once the app ${at === 'away' ? 'is connected again' : 'has caught up'}.`;
}
/** What the agent is at in `chatId`: threads are newest first, and it works on the oldest that's open, while the later ones wait their turn or are taken along. */
export function runIn(threads: AppContext['state']['threads'], chatId: string): AppContext['state']['threads'][number] | undefined {
    return threads.filter(thread => thread.state === 'running' && thread.chatId === chatId).at(-1);
}
/** The chat whose run a message in `chatId` waits for, if it waits for one. */
export function waitsFor(ctx: Chats, chatId: string): string | null {
    return ctx.sideChats?.waitsFor(chatId) ?? null;
}
/** The chats whose message waits for another chat's run. */
export function waitingChats(ctx: Chats): readonly string[] {
    return ctx.sideChats === undefined ? [] : ctx.state.chats.map(chat => chat.id).filter(chatId => waitsFor(ctx, chatId) !== null);
}
/** Whether `chatId` is one of the owner's side chats, in an app connected to Hatchling. */
export function isSideChat(ctx: Chats, chatId: string): boolean {
    return ctx.sideChats !== undefined && chatId !== MAIN && ctx.state.chats.some(chat => chat.id === chatId && chat.channelId === null);
}
/** What the chat that files and calls are in is called: only with others beside it is it the main one. */
export function homeChat(ctx: Chats): string {
    return ctx.sideChats !== undefined && ctx.state.chats.length > 1 ? 'the main chat' : 'the chat';
}
/** What a chat is called in a sentence. */
export function chatName(ctx: Chats, chatId: string): string {
    return calledChat(ctx.state.chats, chatId);
}
/** The way to another chat, from a line that came while the owner did something else: `what` it leads to, so that no press is taken for another. */
function wayTo(label: string, id: string, what: string, go: () => void): HTMLElement {
    const way = button(label, go, { variant: 'link', id });
    const row = h('div', { class: 'chat-way' }, way);
    onlyWhenMeant(row, what);
    return row;
}
/** What a message waits for, whose turn comes once the run in `forChat` is over. */
export function waitedWords(ctx: AppContext, forChat: string): string {
    // The broker doesn't say whether that run waits for the answer: most of what it asks holds none up, as something to remember. So it's said as it's so either way.
    return ctx.approvals.pending(forChat).length === 0 ? `Waiting for the agent to finish in ${chatName(ctx, forChat)}` : `The agent asks you something in ${chatName(ctx, forChat)}. Your message goes once it’s done there.`;
}
/** What the message in the open chat waits for, as one chat's run goes at a time: whose, and the way there, where it can be stopped or answered. */
export function waitingWords(ctx: AppContext, forChat: string): HTMLElement {
    const [request] = ctx.approvals.pending(forChat);
    const words = waitedWords(ctx, forChat);
    return h('div', { class: 'turn-state', id: 'waits-for-chat', role: 'status' }, icon('clock', 14), h('span', { class: 'waits-for' }, words),
    // One that was just deleted has no page: its run ends by itself.
    ctx.state.chats.some(chat => chat.id === forChat) ? wayTo(request === undefined ? 'Open that chat' : 'Review', 'open-waited-chat', `waited-${forChat}-${request?.id ?? ''}`, () => {
        if (request === undefined)
            ctx.navigate('chat', forChat);
        else
            reviewInChat(ctx, request);
    }) : null);
}
/** That the agent asked something in another chat than the open one, what was asked last first, as in the queue: nothing else in this one shows it. A screen reader was told as it was asked. */
export function askedElsewhere(ctx: AppContext): HTMLElement | null {
    if (ctx.sideChats === undefined)
        return null;
    // Said already, where this chat's own message waits for that one's run.
    const said = waitsFor(ctx, ctx.ui.chatId);
    const elsewhere = ctx.approvals.pending().filter(request => request.chatId !== ctx.ui.chatId && request.chatId !== said && ctx.state.chats.some(chat => chat.id === request.chatId));
    const [first] = elsewhere;
    if (first === undefined)
        return null;
    return h('div', { class: 'turn-state', id: 'asked-elsewhere', 'data-motion': 'asked-elsewhere' }, icon('shield', 14), h('span', { class: 'waits-for' }, askedWords(ctx, first, elsewhere)), wayTo('Review', 'review-elsewhere', `elsewhere-${first.id}`, () => reviewInChat(ctx, first)));
}
function askedWords(ctx: AppContext, first: TaskApproval, all: readonly TaskApproval[]): string {
    const others = new Set(all.map(request => request.chatId)).size - 1;
    return `Hatchling needs your answer in ${chatName(ctx, first.chatId)}${others === 0 ? '' : others === 1 ? ' and one more chat' : ` and ${others} more chats`}.`;
}
/** What only the main chat takes, said where it's asked for in another. */
const ONLY_MAIN: Readonly<Record<'files' | 'call', readonly [
    title: string,
    said: string
]>> = {
    files: ['Files go in the main chat', 'You give Hatchling files, and get files from it, in the main chat only. What you’ve written here stays.'],
    call: ['Calls are in the main chat', 'You call Hatchling from the main chat only. What you’ve written here stays.'],
};
/** Says that only the main chat takes `what`, with the way there. */
export function onlyInMain(ctx: AppContext, what: 'files' | 'call'): void {
    const [title, said] = ONLY_MAIN[what];
    ctx.dialogs.confirm(title, said, () => ctx.navigate('chat', MAIN), { label: 'Open Main chat' });
}
/** What a side chat with nothing said in it says it is, by what it shares (WO-082). */
type Start = readonly [
    title: string,
    said: string
];
const SEPARATE_START: Start = ['Kept to itself', 'Hatchling isn’t given anything from your other chats or its memory here. What you ask it to remember stays in this chat, and goes when you delete it. What you schedule here answers here, without this chat’s memory. Files and calls are in the main chat. All chats use the same computer and browser.'];
export function sideChatStart(ctx: AppContext): Start {
    const port = ctx.sideChats;
    if (port?.sharing(ctx.ui.chatId) !== 'separate')
        return SHARED_START;
    const uses = port.uses(ctx.ui.chatId).map(id => port.called(id));
    return uses.length === 0 ? SEPARATE_START : ['Kept to itself, and may use others', `Hatchling can also look in ${inWords(uses)} here, as you picked. It only reads there. What you ask it to remember stays in this chat, and goes when you delete it. What you schedule here answers here, without this chat’s memory. Files and calls are in the main chat. All chats use the same computer and browser.`];
}
const SHARED_START: Start = ['A conversation of its own', 'It starts with nothing said in your other chats. Hatchling has what it remembers here, and can look up what you wrote in the others while your messages are kept, but for those kept separate. What you tell it about yourself here may be remembered at once. It doesn’t look back over this chat later, so ask it to remember what matters. What you schedule here answers here. Files and calls are in the main chat.'];
/** The list's own place in the panel, connected to Hatchling: what it says when it has no chat to show, or couldn't be read. */
export function sideChatsNote(ctx: AppContext, hasChats: boolean): HTMLElement | null {
    const list = ctx.sideChats?.list();
    if (list === undefined || (list.kind === 'read' && hasChats))
        return null;
    switch (list.kind) {
        case 'read':
            return h('p', { class: 'sidebar-empty' }, 'Start a side chat to keep a topic separate.');
        case 'unread':
            return hasChats ? null : h('p', { class: 'sidebar-empty', role: 'status' }, ctx.delivery.connection.kind === 'ready' ? 'Getting your side chats.' : 'Your side chats show here once Hatchling’s connected.');
        case 'none':
            return h('p', { class: 'sidebar-empty' }, list.why);
        case 'failed':
            return h('div', { class: 'sidebar-empty', role: 'status' }, h('p', {}, list.why), button('Try again', () => { void ctx.sideChats?.refresh(); }, { variant: 'link', id: 'retry-side-chats', disabled: ctx.delivery.connection.kind !== 'ready' }));
    }
}
/** Whether the panel has a place for side chats, and whether one can be opened there. */
export function offersSideChats(ctx: Chats): {
    readonly isShown: boolean;
    readonly canOpen: boolean;
} {
    const list = ctx.sideChats?.list();
    if (list === undefined)
        return { isShown: true, canOpen: true };
    return { isShown: list.kind !== 'none' || list.why !== '', canOpen: list.kind !== 'none' };
}
/** The most schedules a chat's delete names, before it says how many more there are. */
const MOST_NAMED = 3;
/** The schedules that answer in the chat being deleted (#1494): `its`, null when that isn't known. Whether they're cancelled with it, which they are till the owner says otherwise, is told to `cancels`. None when none does. */
export function deletedSchedules(its: readonly AnswersHere[] | null, cancels: (isOn: boolean) => void): HTMLElement | null {
    if (its === null)
        return h('p', { class: 'delete-chat-schedules' }, 'Hatchling couldn’t read which schedules answer in this chat. Any that do go on, and bring it back, empty, with their next answer.');
    if (its.length === 0)
        return null;
    const isOne = its.length === 1;
    const more = its.length - MOST_NAMED;
    const box = h('input', { type: 'checkbox', checked: true, 'aria-describedby': 'delete-chat-kept' });
    box.addEventListener('change', () => cancels(box.checked));
    return h('div', { class: 'delete-chat-schedules' }, h('p', {}, isOne ? 'This schedule answers in it:' : `These ${its.length} schedules answer in it:`), h('ul', {}, ...its.slice(0, MOST_NAMED).map(({ called, when }) => h('li', {}, h('strong', {}, called), h('span', {}, when))), more > 0 ? h('li', {}, `and ${more} more`) : null), h('label', {}, box, isOne ? 'Cancel it too' : 'Cancel them too'), h('p', { id: 'delete-chat-kept' }, `If you keep ${isOne ? 'it' : 'them'}, this chat comes back, empty, with the next answer.`));
}
/** What deleting a side chat does, and what it leaves, whatever it shared and when: `left`, the messages not known to have arrived. `hasSchedules`: some may be cancelled with it. `users`: the chats that may use it, by what they're called. */
export function deletedWords(left: ReturnType<AppContext['delivery']['left']>, hasDraft: boolean, hasSchedules = false, users: readonly string[] = []): HTMLElement {
    const many = left.unsent.length;
    const unsent = many > 0 ? [`${many === 1 ? 'the message' : `the ${many} messages`} you haven’t sent yet`] : [];
    const each = [...unsent, ...(hasDraft ? [many > 0 ? 'what’s in its message box' : 'what you’ve written and not sent'] : []), ...(left.unsure.length > 0 ? ['what you sent that may not have arrived'] : [])];
    const own = each.map((words, at) => `, ${at === each.length - 1 ? 'and ' : ''}${words}`).join('');
    return h('div', { class: 'delete-chat-words' }, h('p', {}, h('strong', {}, 'What goes: '), `everything said in it, on all your devices${own}. If Hatchling is working in it, that stops, and what it asked you there is withdrawn. It can’t look up what you wrote there any more. If it was ever separate, what was kept for this chat alone goes too.`), users.length === 0 ? null : h('p', {}, `You let ${inWords(users)} use this chat, and that ends. What was remembered there from here stays there.`), h('p', {}, h('strong', {}, 'What stays: '), `what Hatchling remembers for all your chats, also what it learned here while this chat shared, ${hasSchedules ? 'the schedules you don’t cancel' : 'the schedules you asked for'}, and files Hatchling made. What you decided in it stays too, without its words if it was separate then or is now. What scheduled work or a follow-up from here was sent and answered stays for up to 7 days. A backup made before still has the chat.`));
}
/** The page of a chat the app can't show yet: its list is still to come, or couldn't be read. What was being written in it is kept. */
export function unknownChat(ctx: AppContext): HTMLElement {
    const list = ctx.sideChats?.list();
    const isFailed = list?.kind === 'failed';
    const isComing = !isFailed && ctx.delivery.connection.kind === 'ready';
    const [title, said] = isFailed ? ['This chat can’t be shown now', list.why] : isComing ? ['Opening this chat', 'Getting your side chats.'] : ['This chat isn’t here yet', 'It shows here once Hatchling’s connected.'];
    const draft = ctx.ui.draft.trim() === '' ? '' : ' What you’ve written in it is kept.';
    const body = h('div', { class: `history-placeholder${isComing ? ' is-loading' : ''}`, role: 'status', 'aria-live': 'polite' }, h('span', { class: 'history-state-icon' }, icon(isFailed ? 'warning' : 'chat', 25)), h('h2', {}, title), h('p', {}, `${said}${draft}`));
    if (isComing)
        body.prepend(h('div', { class: 'history-skeleton', 'aria-busy': true, 'aria-hidden': true }, skeletonContent('chat')));
    else
        body.append(h('div', { class: 'history-state-actions' }, isFailed ? button('Try again', () => { void ctx.sideChats?.refresh(); }, { icon: 'refresh', variant: 'primary', disabled: ctx.delivery.connection.kind !== 'ready', id: 'retry-side-chat' }) : null, button('Open Main chat', () => ctx.navigate('chat', MAIN), { variant: 'ghost', id: 'open-main-chat' })));
    return h('div', { class: 'chat-scroll has-history-state' }, h('div', { class: 'chat-column' }, body));
}
/** The boxes with what the owner hadn't sent in chats that were deleted, in each app: until each is copied whole, or let go of. */
const unsentIn = new WeakMap<object, Set<HTMLElement>>();
/** Whether leaving `ctx` would lose what's only in one of them. */
export function holdsUnsent(ctx: object): boolean {
    return (unsentIn.get(ctx)?.size ?? 0) > 0;
}
/** What the owner had left in a chat that was deleted: what they hadn't sent, and what may have arrived, as Hatchling hadn't said. */
export type LeftWords = Readonly<Record<'unsent' | 'unsure', string>>;
/** Tells the owner that a chat was deleted, on another device or (`isOwn`) as they asked here with no answer heard, with what they had left in it, to copy: it's nowhere else, so it stays until it's copied or they discard it. */
export function deletedElsewhere(ctx: Pick<AppContext, 'dialogs' | 'toast'>, title: string, left: LeftWords, isOwn: boolean): void {
    const each = ([['What you hadn’t sent', left.unsent], ['What may have arrived', left.unsure]] as const).filter(([, words]) => words.trim() !== '');
    if (each.length === 0) {
        ctx.toast(`“${title}” was deleted${isOwn ? '' : ' on another device'}.`);
        return;
    }
    // The keyboard goes here, where the owner may have been typing: nothing they press on changes it, or closes this.
    const boxes = each.map(([label, words], at) => {
        const box = h('textarea', { rows: each.length === 1 ? 6 : 3, readonly: true, autofocus: at === 0, 'aria-label': label });
        box.value = words;
        return box;
    });
    const held = unsentIn.get(ctx) ?? new Set();
    unsentIn.set(ctx, held);
    for (const box of boxes)
        held.add(box);
    const copy = button('Copy', () => {
        boxes[0]?.select();
        void navigator.clipboard.writeText(each.map(([, words]) => words).join('\n\n')).then(() => { release(boxes); ctx.toast('Copied'); }, () => ctx.toast('Select the text and copy it.', true));
    }, { icon: 'copy', variant: 'primary' });
    const actions = h('div', { class: 'dialog-actions' }, button('Discard', () => { release(boxes); ref.close(); }, { variant: 'ghost' }), copy);
    // It comes by itself, under whatever the owner was about to press.
    onlyWhenMeant(actions, `deleted-${title}`);
    const said = each.length === 2 ? 'What you hadn’t sent in it is only here now, and so is what may have arrived: Hatchling hadn’t said.' : left.unsure.trim() === '' ? 'What you hadn’t sent in it is only here now.' : 'What you sent last may have arrived: Hatchling hadn’t said. It’s only here now.';
    const shown = boxes.length === 1 ? boxes : boxes.map((box, at) => h('label', { class: 'form-field' }, h('span', {}, each[at]?.[0]), box));
    const ref = ctx.dialogs.open(`“${title}” was deleted`, h('div', { class: 'stack' }, h('p', {}, `It was deleted${isOwn ? ', as you asked' : ' on another device'}. ${said} Copy it if you want to keep it.`), ...shown, actions));
    ref.hold(true);
    const release = (which: readonly HTMLElement[]): void => {
        for (const box of which)
            held.delete(box);
        if (!boxes.some(box => held.has(box)))
            ref.hold(false);
    };
    for (const box of boxes)
        box.addEventListener('copy', () => {
            // Copied by the owner's own keys: a part of it isn't it.
            if (box.selectionStart === 0 && box.selectionEnd === box.value.length)
                release([box]);
        });
}
