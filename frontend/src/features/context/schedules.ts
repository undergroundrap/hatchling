import type { AppContext } from '../../app/context.js';
import type { DeepReadonly, ScheduledJob } from '../../protocol/models.js';
import { h } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { button, iconButton, pill } from '../../components/ui.js';
import { tryAgain } from '../../components/content-state.js';
import { onlyWhenMeant } from '../../components/settled.js';
import { SCHEDULES_LIST, SCHEDULES_UNREAD_ID } from '../../session/attention.js';
import { isConnected } from '../connection/standing.js';
import { createJob } from '../schedule/schedule.js';
/** Which heading a schedule sits under: one that runs once, by its day of the week, or more often; or on an event. */
export function scheduleGroup(job: DeepReadonly<ScheduledJob>): 'Reminders' | 'Daily' | 'Weekly' | 'Events' {
    if (job.kind === 'hook')
        return 'Events';
    if (!job.recurring)
        return 'Reminders';
    // "Weekdays" runs more than once a week: it isn't weekly.
    return /\bweek(ly)?\b|sunday|monday|tuesday|wednesday|thursday|friday|saturday/i.test(job.schedule) ? 'Weekly' : 'Daily';
}
function scheduleLabel(job: DeepReadonly<ScheduledJob>): string {
    if (job.health === 'disabled')
        return 'Paused';
    if (job.health === 'errored')
        return 'Needs attention';
    return /Every \d|Every hour/i.test(job.schedule) ? job.schedule : job.nextRun;
}
/** How a schedule stands, in words, here and on its page. */
export function healthPill(job: DeepReadonly<ScheduledJob>): HTMLElement {
    return job.health === 'disabled' ? pill('Paused') : job.health === 'errored' ? pill('Needs attention', 'failed') : pill('Scheduled', 'success');
}
function scheduleIcon(job: DeepReadonly<ScheduledJob>): HTMLElement {
    const heartbeat = job.title.toLowerCase() === 'heartbeat';
    const calendar = !/Every \d|Every hour/i.test(job.schedule);
    if (heartbeat)
        return h('span', { class: 'schedule-symbol heartbeat' }, icon('heart', 17));
    if (job.kind === 'hook')
        return h('span', { class: 'schedule-symbol event' }, icon('link', 23));
    // A one-off is a reminder: a bell, as the heading it sits under says.
    if (!job.recurring)
        return h('span', { class: 'schedule-symbol event' }, icon('bell', 20));
    return h('span', { class: `schedule-symbol ${calendar ? 'calendar' : 'clock-face'}` }, icon(calendar ? 'calendar' : 'clock', 32), calendar ? h('span', { class: 'schedule-badge' }, icon('clock', 12)) : null);
}
/** Whether what needs the owner says already that the schedules can't be read. */
export function isUnreadSaid(ctx: AppContext): boolean {
    return ctx.attention?.items().some(item => item.id === SCHEDULES_UNREAD_ID) ?? false;
}
const ACTION_LABELS = { retry: 'Run again', resolve: 'Mark resolved', dismiss: 'Dismiss' } as const;
/** The id of the item `id` on the page, for a page that leads to it. */
export const attentionId = (id: string): string => `attention-${id}`;
/** Scheduled work that needs the owner, when there is any: nothing ends silently. */
export function attentionSection(ctx: AppContext, where: 'page' | 'panel'): HTMLElement | null {
    const port = ctx.attention;
    const items = port?.items() ?? [];
    if (port === undefined || !items.length)
        return null;
    const section = h('section', { class: 'schedule-section attention-section', 'aria-label': 'Scheduled work that needs you' }, h('div', { class: 'context-section-heading' }, h('h3', {}, 'Needs you')));
    for (const item of items) {
        // What can't be read isn't put right here, but it may be read by now.
        const retry = item.actions.length === 0 && port.retry !== undefined ? tryAgain(`retry-${item.id}`, port.retry.bind(port)) : null;
        const actions = h('div', { class: 'action-row' }, retry?.button ?? null, retry?.said ?? null, ...item.actions.map(action => button(ACTION_LABELS[action], () => { void port.act(item.id, action).then(result => { ctx.toast(result.message); }); }, { variant: action === 'dismiss' ? 'ghost' : 'primary' })));
        // The list is read again as it's shown: another can come where this one was.
        if (item.actions.length)
            onlyWhenMeant(actions, `attention ${item.id} on the ${where}`);
        section.append(h('article', { class: 'context-job errored attention-item', id: attentionId(item.id), tabindex: -1, 'data-attention': item.id }, h('span', { class: 'schedule-symbol event' }, icon('warning', 20)), h('span', { class: 'context-job-copy' }, h('strong', {}, item.title), h('span', {}, item.detail), item.when === '' ? null : h('span', { class: 'muted text-small' }, `Due ${item.when}`), item.result === null ? null : h('details', {}, h('summary', {}, 'The result'), h('p', { class: 'text-small' }, item.result)), actions)));
    }
    return section;
}
/** Which lists of what may need the owner couldn't be read; the schedules' own is said where they're listed. */
export function attentionUnread(ctx: AppContext): HTMLElement | null {
    const missing = (ctx.attention?.missing?.() ?? []).filter(list => list !== SCHEDULES_LIST);
    return missing.length ? h('p', { class: 'muted' }, `Hatchling couldn’t read ${missing.join(' or ')} just now, so something there may need you too.`) : null;
}
export function renderContextSchedules(ctx: AppContext): HTMLElement {
    const root = h('div', { class: 'context-schedules' });
    const attention = attentionSection(ctx, 'panel');
    if (attention)
        root.append(attention);
    const unread = attentionUnread(ctx);
    if (unread)
        root.append(unread);
    let first = true;
    for (const group of ['Reminders', 'Daily', 'Weekly', 'Events']) {
        const jobs = ctx.state.jobs.filter((job) => job.goalId === null && scheduleGroup(job) === group);
        if (!jobs.length)
            continue;
        // The first heading shown carries the way to add more.
        const section = h('section', { class: 'schedule-section' }, h('div', { class: 'context-section-heading' }, h('h3', {}, group), first ? iconButton('plus', 'Add scheduled work', () => createJob(ctx), 'context-heading-action') : null));
        first = false;
        for (const job of jobs) {
            const row = h('button', { type: 'button', class: `context-job ${job.health}`, 'aria-label': `Open schedule: ${job.title}`, 'aria-description': scheduleLabel(job) }, scheduleIcon(job), h('span', { class: 'context-job-copy' }, h('strong', {}, job.title), h('span', {}, scheduleLabel(job))));
            row.addEventListener('click', () => openJobDetail(ctx, job.id));
            section.append(row);
        }
        root.append(section);
    }
    // Beside something that needs the owner, it isn't said that there's none.
    const listed = ctx.attention?.listed?.() ?? 'read';
    if (listed === 'failed' && !isUnreadSaid(ctx))
        root.append(h('p', { class: 'muted' }, 'Hatchling couldn’t read your schedules just now.'));
    if (!ctx.state.jobs.length)
        root.append(...(attention || listed === 'failed' ? [] : [h('p', { class: 'muted' }, listed === 'unread' ? isConnected(ctx) ? 'Reading your schedules…' : 'What’s scheduled shows here once Hatchling’s connected.' : 'No scheduled work yet. A reminder, a check or a short report can run at a time you pick.')]), button('Add scheduled work', () => createJob(ctx), { icon: 'plus' }));
    root.append(button('Manage all scheduled work', () => ctx.navigate('schedule'), { variant: 'ghost', className: 'context-manage-link', icon: 'clock' }));
    return root;
}
export function openJobDetail(ctx: AppContext, id: string): void {
    const job = ctx.state.jobs.find((item) => item.id === id);
    if (!job)
        return;
    const content = h('div', { class: 'stack' }, h('div', { class: 'split-row' }, h('strong', {}, job.schedule), healthPill(job)), h('p', {}, job.limit), h('dl', { class: 'schedule-detail-dates' }, ...(job.lastRun === '' ? [] : [h('dt', {}, 'Last run'), h('dd', {}, job.lastRun)]), h('dt', {}, 'Next run'), h('dd', {}, job.nextRun)), h('p', { class: 'notice muted' }, ctx.state.mode === 'live' ? 'Hatchling runs this whether or not this page is open. Results arrive in your chat.' : 'Scripted schedule. No background job runs when this frontend is closed.'));
    const ref = ctx.dialogs.open(job.title, content, 'schedule-detail');
    content.append(h('div', { class: 'action-row' }, ...(ctx.state.mode === 'live' ? [] : [button('Edit schedule', () => { ref.close(); createJob(ctx, id); }, { icon: 'edit' }), button(job.health === 'disabled' ? 'Resume' : 'Pause', () => { void ctx.run({ type: 'job.toggle', id }); ref.close(); }, { icon: job.health === 'disabled' ? 'play' : 'pause' }), button('Run sample now', () => ctx.dialogs.confirm('Run this sample job?', 'Create one local demonstration result. This does not authorize a new recurrence.', () => { void ctx.run({ type: 'job.run', id }); ref.close(); }, { label: 'Run sample' }), { icon: 'play', disabled: job.health !== 'ok' })]), button('Remove schedule', () => ctx.dialogs.confirm('Remove scheduled work?', ctx.state.mode === 'live' ? 'Future runs stop. Earlier results stay in your chat.' : 'Future sample runs stop. Previously delivered results remain in the ledger.', () => { void ctx.run({ type: 'job.delete', id }); ref.close(); }, { danger: true, label: 'Remove schedule' }), { icon: 'trash', variant: 'danger' })));
}
