// A call in the chat (WO-049): the composer's Call button, and the line above
// it that says what the call is doing and lets the owner mute it, stop what's
// being read out, or end it.
import type { AppContext } from '../../app/context.js';
import type { CallPhase } from '../../session/call.js';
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
/** The Call button, where a call may be made and none is on. */
export function callButton(ctx: AppContext): HTMLElement | null {
    const port = ctx.call;
    if (port === undefined || !port.takes(ctx.ui.chatId) || port.current().kind === 'on')
        return null;
    return iconButton('phone', 'Call Hatchling', () => port.start(), 'call-button');
}
/** The call that's on, or why the last one ended: shown in every chat, as the microphone is open in all of them. */
export function callRow(ctx: AppContext): HTMLElement | null {
    const port = ctx.call;
    const view = port?.current();
    if (port === undefined || view === undefined || view.kind === 'none')
        return null;
    if (view.kind === 'over')
        return h('div', { class: 'file-import-status failed', role: 'status' }, h('span', { class: 'status-glyph', 'aria-hidden': 'true' }, icon('warning', 14)), h('span', {}, view.detail), iconButton('close', 'Dismiss', () => port.dismiss()));
    const doing = view.muted && view.phase === 'listening' ? 'You’re muted.' : DOING[view.phase];
    const unsent = view.unsent === '' ? null : h('span', { class: 'call-unsent' }, 'Not sent, please say it again: ', h('bdi', {}, view.unsent));
    return h('div', { class: 'file-import-status call-row', role: 'status' }, h('span', { class: 'status-glyph', 'aria-hidden': 'true' }, icon('phone', 14)), h('span', {}, doing, unsent), view.phase === 'speaking' ? button('Stop speaking', () => port.hush(), { variant: 'link', id: 'call-hush' }) : null, button(view.muted ? 'Unmute' : 'Mute', () => port.mute(!view.muted), { variant: 'link', id: 'call-mute' }), button('End call', () => port.end(), { variant: 'link', id: 'call-end' }));
}
