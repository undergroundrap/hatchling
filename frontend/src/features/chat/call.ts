// A call with the agent (WO-049): the composer's Call button, and the note on
// every page that says what the call is doing, and lets the owner mute it, stop
// what's being read out, or end it.
import type { AppContext } from '../../app/context.js';
import type { CallPhase } from '../../session/call.js';
import { pauseOf } from '../../app/pause-note.js';
import { h } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { button, iconButton } from '../../components/ui.js';
const DOING: Readonly<Record<CallPhase, string>> = {
    microphone: 'Waiting for you to allow the microphone…',
    starting: 'Starting the call…',
    getting_ready: 'Getting Hatchling’s voice ready…',
    listening: 'Listening. Just talk.',
    working: 'Working on it. You can keep talking.',
    speaking: 'Speaking. It isn’t listening until it’s done.',
};
/** `node`, and where the keyboard goes when using it takes it away. */
function leadsOn(node: HTMLButtonElement, id: string, next: string): HTMLButtonElement {
    node.setAttribute('id', id);
    node.setAttribute('data-focus-next', next);
    return node;
}
/** The Call button, where a call can be made now and none is on. */
export function callButton(ctx: AppContext): HTMLElement | null {
    const port = ctx.call;
    if (port === undefined || !port.takes(ctx.ui.chatId) || port.current().kind === 'on' || ctx.delivery.connection.kind !== 'ready' || pauseOf(ctx) !== null)
        return null;
    return leadsOn(iconButton('phone', 'Call Hatchling', () => port.start(), 'call-button'), 'call-start', 'call-end');
}
/** The call that's on, or why the last one ended: on every page, as the microphone is open on all of them. */
export function callNote(ctx: AppContext): HTMLElement | null {
    const port = ctx.call;
    const view = port?.current();
    if (port === undefined || view === undefined || view.kind === 'none')
        return null;
    if (view.kind === 'over')
        return h('div', { class: 'file-import-status call-note failed' }, h('span', { class: 'status-glyph', 'aria-hidden': 'true' }, icon('warning', 14)), h('span', { role: 'status' }, view.detail), leadsOn(iconButton('close', 'Dismiss', () => port.dismiss()), 'call-dismiss', 'call-start'));
    const doing = view.muted && view.phase === 'listening' ? 'You’re muted.' : DOING[view.phase];
    const unsent = view.unsent === '' ? null : h('span', { class: 'call-unsent' }, ' Not sent, please say it again: ', h('bdi', {}, view.unsent));
    const after = 'call-dismiss call-start';
    return h('div', { class: 'file-import-status call-note' }, h('span', { class: 'status-glyph', 'aria-hidden': 'true' }, icon('phone', 14)), h('span', { role: 'status' }, doing, unsent), view.phase === 'speaking' ? leadsOn(button('Stop speaking', () => port.hush(), { variant: 'link' }), 'call-hush', `call-mute ${after}`) : null, leadsOn(button(view.muted ? 'Unmute' : 'Mute', () => port.mute(!view.muted), { variant: 'link' }), 'call-mute', after), leadsOn(button('End call', () => port.end(), { variant: 'link' }), 'call-end', after));
}
