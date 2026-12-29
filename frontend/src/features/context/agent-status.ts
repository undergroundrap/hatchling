import type { TaskApproval } from '../../session/task-approvals.js';
import type { ConnectionState } from '../../session/chat-session.js';
import type { AppState, DeepReadonly, IconName } from '../../protocol/models.js';
import type { PauseView } from '../../session/setup.js';
import type { AppContext } from '../../app/context.js';
import { pauseOf } from '../../app/pause-note.js';
import { runIn } from '../chat/side-chats.js';
export interface AgentStatus {
    label: string;
    detail: string;
    kind: 'connected' | 'working' | 'waiting' | 'paused';
    icon: IconName;
    threadId: string | null;
}
/** Status is derived from active adapter work, never a cosmetic clock or random rotating phrase. */
export function agentStatus(state: DeepReadonly<AppState>, connection?: ConnectionState, approvals: readonly TaskApproval[] = [], paused: PauseView | null = null, isWaiting: (chatId: string) => boolean = () => false, isUnheard: (chatId: string) => boolean = () => false): AgentStatus {
    if (connection && connection.kind !== 'ready') {
        const labels = { offline: 'Offline', reconnecting: 'Reconnecting', restarting: 'Workspace restarting', unavailable: 'Service unavailable', 'sign-in-required': 'Session needs attention', locked: 'Locked' };
        return { label: labels[connection.kind], detail: connection.detail, kind: 'waiting', icon: ['reconnecting', 'restarting'].includes(connection.kind) ? 'refresh' : 'warning', threadId: null };
    }
    const approval = approvals.find(request => request.status === 'pending');
    if (approval)
        return { label: 'Waiting for approval', detail: approval.description, kind: 'waiting', icon: 'shield', threadId: approval.threadId };
    // What only waits for another chat's run isn't what the agent does.
    const running = state.threads.filter((thread) => thread.state === 'running');
    const first = running.find((thread) => !isWaiting(thread.chatId ?? '')) ?? running[0];
    // On a real install a chat's messages are worked on one after the other, the oldest first.
    const active = state.mode === 'live' && first?.chatId !== undefined ? runIn(state.threads, first.chatId) : first;
    if (state.turn === 'interrupted')
        return { label: 'Work is paused', detail: 'Resume the saved activity when ready.', kind: 'paused', icon: 'pause', threadId: state.threads.find((thread) => thread.state === 'interrupted')?.id ?? null };
    if (state.turn === 'stalled')
        return { label: 'Waiting on a source', detail: 'Work has stopped until the required source is available.', kind: 'waiting', icon: 'clock', threadId: null };
    if (state.turn === 'awaiting')
        return { label: 'Waiting for confirmation', detail: 'No sensitive action continues before approval.', kind: 'waiting', icon: 'shield', threadId: active?.id ?? null };
    if (active)
        return { label: active.statusTitle, detail: active.subtitle, kind: 'working', icon: 'run', threadId: active.id };
    // Its own record says when nothing is heard of a session.
    const browser = state.browserTasks.find((task) => (task.state === 'running' || task.state === 'parked') && !state.threads.some(thread => thread.id === `browser:${task.id}` && thread.state === 'interrupted'));
    if (browser)
        return { label: browser.controller === 'user' ? 'Waiting for you' : browser.state === 'parked' ? 'Waiting for confirmation' : browser.statusTitle, detail: browser.step, kind: browser.controller === 'user' || browser.state === 'parked' ? 'waiting' : 'working', icon: 'browser', threadId: null };
    // Work that went on as the connection ended, and wasn't heard of since: it may go on still, so nothing says that none does.
    // It goes by the chat: what was asked there may be too old to be among the threads.
    const unheard = state.chats.find(chat => isUnheard(chat.id));
    if (unheard)
        return { label: 'Not known now', detail: 'Nothing heard of the agent since the connection was lost.', kind: 'waiting', icon: 'refresh', threadId: state.threads.find(thread => thread.chatId === unheard.id && thread.state === 'interrupted' && !thread.endedAt)?.id ?? null };
    if (state.turn === 'working')
        return { label: 'Working on it', detail: 'Waiting for the first concrete activity update.', kind: 'working', icon: 'run', threadId: null };
    // The owner's pause (WO-070) holds back only what runs without them: what's theirs is said first.
    if (paused !== null)
        return { label: 'Paused', detail: paused.by === 'away' ? 'Paused while you were away. Only schedules you marked to keep running run until you resume.' : 'Nothing runs without you until you resume.', kind: 'paused', icon: 'pause', threadId: null };
    return { label: 'Connected', detail: state.mode === 'scripted' ? 'Connected to the local scripted adapter. No live agent.' : 'Ready. Nothing is running.', kind: 'connected', icon: 'connected', threadId: null };
}
/** The agent's status as the app knows it now. */
export function agentStatusNow(ctx: AppContext): AgentStatus {
    return agentStatus(ctx.state, ctx.delivery.connection, ctx.approvals.pending(), pauseOf(ctx), chatId => (ctx.sideChats?.waitsFor(chatId) ?? null) !== null, chatId => (ctx.sideChats?.missed(chatId) ?? null) !== null);
}
