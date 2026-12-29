// A call with the agent (WO-049): the Call button, and on every page what the
// call is doing, the agent's picture with a ring that shows it (#1376), and the
// buttons to mute it, stop what's being read out, or end it.
import type { AppContext } from '../../app/context.js';
import type { CallPhase, CallView } from '../../session/call.js';
import { pauseOf } from '../../app/pause-note.js';
import { avatarSource, floatingAgent, offersAgent } from '../context/presence.js';
import { callRing, endRing } from './call-ring.js';
import { homeChat, isSideChat, onlyInMain, runIn, waitedWords, waitsFor } from './side-chats.js';
import { h } from '../../components/dom.js';
import { elapsedSince } from '../../components/elapsed.js';
import { icon } from '../../components/icons.js';
import { iconButton } from '../../components/ui.js';
const DOING: Readonly<Record<CallPhase, string>> = {
    microphone: 'Waiting for you to allow the microphone…',
    starting: 'Starting the call…',
    getting_ready: 'You can talk already.',
    listening: 'Listening. Just talk.',
    working: 'You can keep talking.',
    speaking: 'Speaking. It isn’t listening until it’s done.',
};
/** Where it would say to talk, to an owner who's muted. */
const MUTED: Readonly<Partial<Record<CallPhase, string>>> = {
    getting_ready: 'You’re muted.',
    listening: 'You’re muted.',
    working: 'You’re muted.',
    speaking: 'Speaking. You’re muted.',
};
type OnCall = Extract<CallView, {
    kind: 'on';
}>;
/** How long it may take until the call is ready, by the last time. It's said once, not counted down, so a screen reader isn't told every second. */
function readyIn({ phase, ready }: OnCall): string {
    if (phase !== 'getting_ready')
        return '';
    const usual = ready?.usual ?? null;
    return usual === null ? 'Getting ready. This can take a minute. ' : `Getting ready: about ${Math.max(5, 5 * Math.round(usual / 5000))} seconds, as last time. `;
}
/** What keeps the agent from the owner's words for now: its question to them, or its work in another chat. */
function heldUp(ctx: AppContext): string | null {
    const waited = waitsFor(ctx, 'main');
    return waited !== null ? `${waitedWords(ctx, waited).replace(/\.$/u, '')}. ` : ctx.usage?.isAsking('main') === true ? `It waits for your answer, in ${homeChat(ctx)}. ` : null;
}
/** The step the agent is at, as its chat says it, and for how long it's at work. It isn't told a screen reader each time: that the agent works is. */
function step(ctx: AppContext): HTMLElement {
    const running = runIn(ctx.state.threads, 'main');
    return h('span', { class: 'call-doing' }, h('span', { class: 'working-label' }, running?.statusTitle ?? 'Working on it'), ' ', running?.startedAt ? elapsedSince(running.startedAt, ctx.usage?.askedFor('main')) : null);
}
/** Where the keyboard goes from what goes away as it's used: never to a button, or the next press of the same key would use that. */
const NEXT = 'call-note main artifact-dock-title';
function leadsOn<T extends HTMLElement>(node: T, id: string): T {
    node.setAttribute('id', id);
    node.setAttribute('data-focus-next', NEXT);
    return node;
}
function note(kind: string, ...children: (HTMLElement | null)[]): HTMLElement {
    return leadsOn(h('div', { class: `call-note ${kind}`, role: 'group', 'aria-label': 'Call', tabindex: -1 }, ...children), 'call-note');
}
/** How a call that's on is laid out: a card beside the page, the phone's picture at the top of the chat, or one row. */
export type CallForm = 'card' | 'top' | 'row';
/** The widest window that's laid out as a phone's. */
const PHONE = 800;
/** The narrowest page with room for the card, and for words beside it. */
const CARD_ROOM = 540;
/** The lowest window with room for the picture above the chat. */
const TOP_ROOM = 500;
/** The form for a page `room` wide, in a window of `width` by `height`. */
export function callForm({ width, height, room, isChat }: {
    readonly width: number;
    readonly height: number;
    readonly room: number;
    readonly isChat: boolean;
}): CallForm {
    if (width > PHONE && room >= CARD_ROOM)
        return 'card';
    return isChat && height > TOP_ROOM ? 'top' : 'row';
}
/** The Call button, where a call can be made now, which the app doesn't ask for until it knows what it missed, and none is on: in a wide window at the chat's top right, where the card then comes, and on a phone in the composer. */
export function callButton(ctx: AppContext, place: 'top' | 'composer'): HTMLElement | null {
    const port = ctx.call;
    // A side chat says that calls are in the main one.
    const isSide = isSideChat(ctx, ctx.ui.chatId);
    if (port === undefined || (innerWidth > PHONE) !== (place === 'top') || !(isSide || port.takes(ctx.ui.chatId)) || port.current().kind === 'on' || ctx.delivery.connection.kind !== 'ready' || ctx.inbox?.caughtUp() === false || pauseOf(ctx) !== null)
        return null;
    return leadsOn(iconButton('phone', 'Call Hatchling', () => isSide ? onlyInMain(ctx, 'call') : port.start(), 'call-button'), 'call-start');
}
/** The agent's picture on a call: the way to its panel where the small round one is without a call, and elsewhere only a picture. */
function picture(ctx: AppContext): HTMLElement {
    const source = avatarSource(ctx);
    return offersAgent(ctx) ? leadsOn(floatingAgent(ctx, source), 'call-picture') : h('img', { class: 'call-portrait', src: source, alt: '' });
}
/** Words too long for their place can be scrolled with the keyboard too, and others aren't a stop on its way. */
export function reachWords(note: HTMLElement): void {
    const words = note.querySelector<HTMLElement>('.call-words');
    if (words !== null)
        words.tabIndex = words.scrollHeight > words.clientHeight ? 0 : -1;
}
/** The call that's on, or why the last one ended: on every page, as the microphone is open on all of them. */
export function callNote(ctx: AppContext): HTMLElement | null {
    const port = ctx.call;
    const view = port?.current();
    if (view?.kind !== 'on')
        endRing(ctx);
    if (port === undefined || view === undefined || view.kind === 'none')
        return null;
    if (view.kind === 'over')
        return note(`file-import-status${view.asked ? '' : ' failed'}`, h('span', { class: 'status-glyph', 'aria-hidden': 'true' }, icon(view.asked ? 'phone' : 'warning', 14)), h('span', { role: 'status' }, view.detail), leadsOn(iconButton('close', 'Dismiss', () => port.dismiss()), 'call-dismiss'));
    const why = ctx.tray?.waits('main');
    const isHeld = why === 'secret' || why === 'telling';
    const doing = why === 'secret' ? `It hears only silence for now: a file that may hold a secret waits for your word, in ${homeChat(ctx)}.` : why === 'telling' ? 'It hears only silence for a moment: Hatchling is being told of the file you allowed.' : `${readyIn(view)}${(view.muted ? MUTED[view.phase] : undefined) ?? DOING[view.phase]}`;
    const heldBy = view.phase === 'working' ? heldUp(ctx) : null;
    const working = view.phase !== 'working' ? null : heldBy === null ? h('span', { class: 'sr-only' }, 'Working on it. ') : h('span', { class: 'call-held' }, heldBy);
    const unsent = view.unsent === null ? null : h('span', { class: 'call-unsent' }, ...(view.unsent === '' ? [' That couldn’t be made out. Please say it again.'] : [' Not sent, please say it again: ', h('bdi', {}, view.unsent)]));
    // Muted or held back, it's silent for a reason that's said already.
    const name = view.muted || isHeld || view.phase === 'speaking' ? null : view.quiet ?? null;
    const quiet = name === null ? null : h('span', { class: 'call-unsent' }, ' No voice yet from ', name === '' ? 'your microphone' : h('bdi', {}, name), '. If that’s the wrong one, choose another in your browser’s settings and call again.');
    // Each has a place of its own, so none moves under the pointer as another comes and goes.
    const mute = view.phase === 'microphone' ? null : leadsOn(iconButton('mic', view.muted ? 'Unmute' : 'Mute', () => port.mute(!view.muted), `call-control${view.muted ? ' is-muted' : ''}`), 'call-mute');
    const hush = view.phase === 'speaking' ? leadsOn(iconButton('stop', 'Stop speaking', () => port.hush(), 'call-control'), 'call-hush') : null;
    const end = leadsOn(iconButton('phone', 'End call', () => port.end(), 'call-control'), 'call-end');
    // Only the words scroll. Other words not sent start at their top again.
    const words = leadsOn(h('div', { class: 'call-words', role: 'group', 'aria-label': 'What the call is doing', tabindex: -1, 'data-scroll': `call-words ${view.unsent ?? ''}` }, view.phase === 'working' && heldBy === null ? step(ctx) : null, h('span', { role: 'status' }, working, doing, unsent, quiet)), 'call-words');
    return note('call-on', callRing(ctx, port, view, picture(ctx), { isHeld, isStill: heldBy !== null }), h('div', { class: 'call-controls' }, mute, hush, end), words);
}
