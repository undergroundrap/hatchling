import type { AppContext } from '../../app/context.js';
import type { DeepReadonly, ScheduledJob } from '../../protocol/models.js';
import { isConnected, listStanding } from '../connection/standing.js';
import { h, replacePreservingFocus, valueOf } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { button, emptyState, field, infoRow, menu, pill, selectField, tabs, textareaField, toggle } from '../../components/ui.js';
import type { ScheduleEditing } from '../../session/schedule-edit.js';
import { attentionSection, attentionUnread, healthPill, isUnreadSaid, schedulerOff } from '../context/schedules.js';
import { onlyWhenMeant } from '../../components/settled.js';
import { programLines, revealedRun, revealedValue } from '../approvals/fields.js';
import { nextRunNote } from './next-run.js';
import { liveNotifications } from '../notifications/notifications.js';
/** What a schedule marked to keep running while the owner is away says on its card (WO-070). */
const KEEPS_RUNNING_SAID = 'Keeps running while Hatchling is paused for your being away.';
/** The card menu's item to mark a schedule to keep running while the owner is away, or unmark it: none for one that can't be marked. */
export function keepRunningItem(ctx: AppContext, id: string): {
    label: string;
    icon: 'play' | 'pause';
    action: () => void;
}[] {
    const port = ctx.attention;
    const kept = port?.keepsRunning?.(id);
    if (port?.keepRunning === undefined || kept === undefined)
        return [];
    const mark = port.keepRunning.bind(port);
    const on = !kept;
    return [{ label: on ? 'Keep running while I’m away' : 'Pause it with everything else while I’m away', icon: on ? 'play' : 'pause', action: () => { void mark(id, on).then(result => { ctx.toast(result.message, !result.ok); ctx.render(); }); } }];
}
/** The way to change a schedule, for its card's menu and its details: none for one that can't be changed. */
export function editItem(ctx: AppContext, id: string): {
    label: string;
    icon: 'edit';
    action: () => void;
}[] {
    if (ctx.state.mode !== 'live')
        return [{ label: 'Edit schedule', icon: 'edit', action: () => createJob(ctx, id) }];
    const editing = ctx.scheduleEdits?.editing(id);
    if (editing === undefined)
        return [];
    if (editing.kind === 'feed')
        return [{ label: 'Change it on the Feed page', icon: 'edit', action: () => { ctx.ui.feedPromptOpen = true; ctx.navigate('feed'); } }];
    return [{ label: 'Edit schedule', icon: 'edit', action: () => {
                // As it is now: the page may have been drawn before it changed.
                const now = ctx.scheduleEdits?.editing(id);
                if (now?.kind === 'form')
                    createJob(ctx, id, now);
                else
                    ctx.toast(now?.kind === 'waits' ? now.why : 'This schedule can’t be changed any more.', true);
            } }];
}
/** The card's note that a schedule keeps running while the owner is away: none for one that doesn't. */
export function keepsRunningNote(ctx: AppContext, id: string): HTMLElement | null {
    return ctx.attention?.keepsRunning?.(id) === true ? h('p', { class: 'text-small muted' }, KEEPS_RUNNING_SAID) : null;
}
/** The runs whose Stop is on its way: a second press does nothing. */
const stopping = new Set<string>();
/** When the run of `job` that's going on now started, with the way to stop it alone (#1584): none when none is. */
export function runningNote(ctx: AppContext, job: DeepReadonly<ScheduledJob>): HTMLElement | null {
    const port = ctx.attention, now = port?.running?.(job.id);
    if (port?.stopRun === undefined || now === undefined)
        return null;
    const stopRun = port.stopRun.bind(port), { run, since } = now;
    const stop = button('Stop', () => {
        if (stopping.has(run))
            return;
        stopping.add(run);
        ctx.render();
        void stopRun(job.id, run).then(result => { ctx.toast(result.message, !result.ok); }).finally(() => {
            stopping.delete(run);
            ctx.render();
        });
    }, { icon: 'stop', id: `schedule-stop-${job.id}` });
    stop.setAttribute('aria-label', `Stop this run of ${job.title}`);
    // It goes once the run is over: the keyboard goes on to the card's words.
    stop.setAttribute('data-focus-next', `schedule-card-${job.id} main`);
    // Not off, so that it keeps the keyboard.
    if (stopping.has(run))
        stop.setAttribute('aria-disabled', 'true');
    const actions = h('div', { class: 'action-row' }, stop);
    // It can come, or be of a later run, just as something else is pressed.
    onlyWhenMeant(actions, `stop ${job.id} ${run}`);
    return h('div', { class: 'split-row job-running' }, h('p', { class: 'text-small' }, `Started ${since}`), actions);
}
/** The schedules whose Clear note is on its way: a second press does nothing. */
const clearing = new Set<string>();
/** How far a run of `job` that stopped before it was finished got, in the agent's words, with the way to clear it: none when nothing is kept of it. */
export function runNote(ctx: AppContext, job: DeepReadonly<ScheduledJob>): HTMLElement | null {
    const port = ctx.attention, note = port?.note?.(job.id);
    if (port?.clearNote === undefined || note === undefined)
        return null;
    const clearNote = port.clearNote.bind(port);
    const clear = button('Clear note', () => {
        if (clearing.has(job.id))
            return;
        clearing.add(job.id);
        ctx.render();
        void clearNote(job.id).then(result => { ctx.toast(result.message, !result.ok); }).finally(() => {
            clearing.delete(job.id);
            ctx.render();
        });
    }, { id: `schedule-clear-note-${job.id}` });
    clear.setAttribute('aria-label', `Clear note of ${job.title}`);
    // It goes with the note: the keyboard goes on to the card's words.
    clear.setAttribute('data-focus-next', `schedule-card-${job.id} main`);
    // Not off, so that it keeps the keyboard.
    if (clearing.has(job.id))
        clear.setAttribute('aria-disabled', 'true');
    const actions = h('div', { class: 'action-row' }, clear);
    // Another may have come just as something else is pressed.
    onlyWhenMeant(actions, `clear note ${job.id} ${note.at}`);
    const label = `schedule-note-${job.id}`;
    return h('section', { class: 'job-note', 'aria-labelledby': label }, h('p', { class: 'text-small', id: label }, 'A run stopped before it was finished. This is how far it got, in the agent’s words.'), h('div', { class: 'job-note-text', role: 'group', tabindex: 0, 'aria-label': `Note of ${job.title}`, 'data-scroll': label }, revealedValue(note.text)), h('div', { class: 'split-row' }, h('p', { class: 'text-small muted' }, `Written ${note.at}.${note.isCut ? ' It was longer: only its beginning is kept.' : ''}`), actions));
}
/** What a schedule that runs a script says of it, with the way to read it back: none for one an agent does (WO-079). `where` tells the same schedule's two apart. */
export function scriptNote(ctx: AppContext, id: string, where: 'page' | 'detail' = 'page'): HTMLElement | null {
    const port = ctx.attention;
    const script = port?.script?.(id);
    if (port?.readScript === undefined || script === undefined)
        return null;
    const read = port.readScript.bind(port);
    return h('div', { class: 'split-row' }, h('p', { class: 'text-small muted' }, 'Runs the copy you approved of ', h('code', {}, revealedRun(script.file)), '.'), button('Show script', () => {
        void read(id).then((shown) => {
            if (shown.kind === 'none')
                ctx.toast(shown.why, true);
            else
                ctx.dialogs.open('The script you approved', h('div', { class: 'stack' }, h('p', { class: 'muted text-small' }, 'This is what runs, whatever its file in the agent’s computer says now.'), programLines(shown.text, 'The script')));
        });
    }, { icon: 'file', variant: 'ghost', id: `show-script-${where}-${id}` }));
}
export function renderSchedule(ctx: AppContext): HTMLElement {
    // Said of now: without a connection the page says that instead.
    const off = isConnected(ctx) ? schedulerOff(ctx) : null;
    const page = h('div', { class: 'page schedule-page reading-wide', 'data-scroll': 'schedule' }, h('header', { class: 'page-header' }, h('h1', {}, 'Scheduled work'), off === null ? button('New schedule', () => createJob(ctx), { icon: 'plus', variant: 'primary' }) : null), h('p', { class: 'page-intro muted' }, 'A clear time, a useful result, and a stopping point.'), ctx.state.mode === 'live' ? null : tabs([{ id: 'all', label: 'All work' }, { id: 'time', label: 'Time-based' }, { id: 'hook', label: 'Event hooks' }], ctx.ui.scheduleFilter, (id) => { ctx.ui.scheduleFilter = id; ctx.render(); }));
    const attention = attentionSection(ctx, 'page');
    const jobs = ctx.state.jobs.filter((job) => ctx.ui.scheduleFilter === 'all' || job.kind === ctx.ui.scheduleFilter);
    const port = ctx.attention;
    const listed = port?.listed?.() ?? 'read';
    // One the broker says it can't read is said among what needs the owner, with why: not twice.
    const standing = off ?? (port === undefined ? null : listStanding(ctx, { name: 'schedules', listed: isUnreadSaid(ctx) ? 'read' : listed, shown: jobs.length > 0, kind: 'ideas', again: () => port.retry?.() ?? Promise.resolve(false), detail: jobs.length ? 'These are the ones it last read.' : 'What’s scheduled isn’t shown until it can be read.' }));
    if (standing)
        page.append(standing);
    if (attention)
        page.append(attention);
    const unread = attentionUnread(ctx, 'page');
    if (unread)
        page.append(unread);
    for (const job of jobs) {
        const running = runningNote(ctx, job);
        page.append(h('article', { class: 'job-card', id: `schedule-card-${job.id}`, tabindex: -1, 'data-motion': `job-${job.id}` }, h('header', {}, h('span', { class: 'feature-icon' }, icon(job.kind === 'hook' ? 'link' : 'clock', 22)), h('div', { class: 'row-copy' }, h('h2', {}, job.title), h('p', { class: 'muted text-small' }, job.schedule)), running === null ? healthPill(job) : pill('Working now', 'success'), menu(`Manage ${job.title}`, [...editItem(ctx, job.id), ...(ctx.state.mode === 'live' ? [] : [{ label: job.health === 'disabled' ? 'Enable schedule' : 'Pause schedule', icon: job.health === 'disabled' ? 'play' as const : 'pause' as const, action: () => { void ctx.run({ type: 'job.toggle', id: job.id }); } }, { label: 'Run sample now', icon: 'play' as const, disabled: job.health !== 'ok', action: () => ctx.dialogs.confirm('Run this sample job?', 'This creates a local demonstration result and records its delivery. A one-shot job then disables itself.', () => { void ctx.run({ type: 'job.run', id: job.id }); }, { label: 'Run sample' }) }]), ...keepRunningItem(ctx, job.id), { label: 'Remove schedule', icon: 'trash', danger: true, action: () => ctx.dialogs.confirm('Remove scheduled work?', ctx.state.mode === 'live' ? 'It won’t run again, and a run that’s going on now stops. Earlier results stay in your chat.' : 'Future runs stop. Previously delivered results stay in the delivery ledger.', () => { void ctx.run({ type: 'job.delete', id: job.id }); }, { danger: true, label: 'Remove schedule' }) }], `schedule-menu-${job.id}`)), running, h('p', { class: 'job-limit' }, icon('shield', 14), job.limit), scriptNote(ctx, job.id), keepsRunningNote(ctx, job.id), runNote(ctx, job), job.kind === 'hook' ? h('p', { class: 'text-small muted' }, `${job.source} → ${job.event}`) : null, h('div', { class: 'job-dates' }, job.lastRun === '' ? null : h('div', {}, h('span', { class: 'eyebrow' }, 'Last run'), h('p', {}, job.lastRun)), h('div', {}, h('span', { class: 'eyebrow' }, 'Next'), h('p', {}, job.nextRun, nextRunNote(ctx, job.id))))));
    }
    if (jobs.length > 0 && off === null && port?.notesUnread?.() === true)
        page.append(h('p', { class: 'text-small muted', role: 'status' }, 'Where earlier runs got to can’t be read right now.'));
    // Beside something that needs the owner, it isn't said that there's none.
    const isNone = listed === 'read' && !jobs.length && !attention;
    if (isNone && ctx.ui.scheduleFilter !== 'all')
        page.append(emptyState('clock', 'No scheduled work in this view.'));
    else if (isNone) {
        const empty = emptyState('clock', 'Nothing’s scheduled yet.', 'Ask for something at a set time: a reminder, a check, a short report. Once, or every day.');
        empty.append(button('Schedule something', () => createJob(ctx), { id: 'schedule-first' }));
        page.append(empty);
    }
    if (off === null)
        page.append(h('div', { class: 'notice muted' }, icon('clock', 20), ctx.state.mode === 'live' ? 'Hatchling runs these whether or not this page is open. Results arrive in your chat, unless one sends them elsewhere.' : 'Schedules are local fixtures. This frontend does not execute background work when the page is closed.'), ...(ctx.state.mode === 'live' ? [] : [button('Notification preferences', () => notificationPreferences(ctx), { icon: 'bell' })]));
    return page;
}
/** How often time-based work repeats, as the form offers it. */
type Repeat = 'once' | 'minutes' | 'daily' | 'weekdays' | 'weekly' | 'cron';
const REPEATS: readonly {
    value: Repeat;
    label: string;
}[] = [
    { value: 'once', label: 'Once' },
    { value: 'minutes', label: 'Every few minutes' },
    { value: 'daily', label: 'Every day' },
    { value: 'weekdays', label: 'Every weekday' },
    { value: 'weekly', label: 'Every week' },
    { value: 'cron', label: 'Custom (cron)' },
];
const DAYS: readonly {
    value: string;
    label: string;
}[] = [
    { value: 'mon', label: 'Monday' }, { value: 'tue', label: 'Tuesday' }, { value: 'wed', label: 'Wednesday' },
    { value: 'thu', label: 'Thursday' }, { value: 'fri', label: 'Friday' }, { value: 'sat', label: 'Saturday' }, { value: 'sun', label: 'Sunday' },
];
/** Tomorrow's date on the person's clock, as a date input writes it. */
function tomorrow(): string {
    const day = new Date(Date.now() + 86400000);
    return `${day.getFullYear()}-${String(day.getMonth() + 1).padStart(2, '0')}-${String(day.getDate()).padStart(2, '0')}`;
}
/**
 * The timing the form's fields describe, in the one form the adapters read
 * (`once 2026-11-04 08:00`, `every 5 minutes`, `daily 08:00`, `weekdays 08:00`,
 * `weekly mon 08:00`, `cron <five fields>`), and the same in words.
 */
export function composeWhen(repeat: Repeat, fields: {
    date: string;
    time: string;
    minutes: string;
    day: string;
    cron: string;
}): {
    when: string;
    words: string;
} {
    const day = DAYS.find((item) => item.value === fields.day)?.label ?? fields.day;
    switch (repeat) {
        case 'once': return { when: `once ${fields.date} ${fields.time}`, words: `once, on ${fields.date} at ${fields.time}` };
        case 'minutes': return { when: `every ${fields.minutes} minutes`, words: `every ${fields.minutes} minutes` };
        case 'daily': return { when: `daily ${fields.time}`, words: `every day at ${fields.time}` };
        case 'weekdays': return { when: `weekdays ${fields.time}`, words: `every weekday at ${fields.time}` };
        case 'weekly': return { when: `weekly ${fields.day} ${fields.time}`, words: `every ${day} at ${fields.time}` };
        case 'cron': return { when: `cron ${fields.cron.trim()}`, words: `on the cron schedule ${fields.cron.trim()}` };
    }
}
/** The form's fields for the timing `text`, as `composeWhen` writes it: those it doesn't say are left out. */
export function readWhen(text: string): {
    repeat: Repeat;
    date?: string;
    time?: string;
    minutes?: string;
    day?: string;
    cron?: string;
} {
    const [kind = '', first = '', second = ''] = text.split(' ');
    switch (kind) {
        case 'once': return { repeat: 'once', date: first, time: second };
        case 'every': return { repeat: 'minutes', minutes: first };
        case 'daily':
        case 'weekdays': return { repeat: kind, time: first };
        case 'weekly': return { repeat: 'weekly', day: first, time: second };
        default: return { repeat: 'cron', cron: text.slice(kind.length + 1) };
    }
}
/** One editor for the compact context pane and the full workspace. Recurrence is always reapproved. Connected to Hatchling, `editing` is the schedule being changed, as it is. */
export function createJob(ctx: AppContext, id?: string, editing?: Extract<ScheduleEditing, {
    kind: 'form';
}>): void {
    const existing = ctx.state.jobs.find((job) => job.id === id);
    let kind: 'time' | 'hook' = existing?.kind ?? 'time';
    let recurring = existing?.recurring ?? false;
    const { repeat: repeated, ...timed } = editing === undefined ? { repeat: undefined } : readWhen(editing.when);
    let repeat: Repeat = repeated ?? (existing?.recurring ? 'daily' : 'once');
    let saving = false;
    const here = Intl.DateTimeFormat().resolvedOptions().timeZone;
    const zone = editing?.zone ?? here;
    const draft = { title: editing?.task ?? existing?.title ?? '', schedule: existing?.schedule ?? '', source: existing?.source ?? 'GitHub', event: existing?.event ?? 'Pull request opened', date: tomorrow(), time: '09:00', minutes: '15', day: 'mon', cron: '', channel: editing?.channel ?? '', ...timed };
    const body = h('div', { class: 'stack' });
    const problem = h('p', { class: 'notice text-small', role: 'alert', hidden: true });
    /** Says `message` under the form. */
    const say = (message: string): void => {
        problem.textContent = message;
        problem.hidden = false;
        problem.scrollIntoView({ block: 'nearest' });
    };
    const render = (): void => {
        const repeats = (): boolean => kind === 'time' ? repeat !== 'once' : recurring;
        const approvalLabel = (): string => saving ? 'Saving…' : repeats() ? (existing ? 'Save and approve this recurrence' : 'Create and approve this recurrence') : (existing ? 'Save one run only' : 'Create one run only');
        // What a script does was settled when it was approved: only its name can change here.
        const what = editing?.isScript === true ? 'Name' : 'What should happen?';
        const form = h('form', { class: 'stack' }, ctx.state.mode === 'live' ? null : tabs([{ id: 'time', label: 'At a time' }, { id: 'hook', label: 'When something changes' }], kind, (next) => { kind = next; render(); }), draft.title.includes('\n')
            // A line of its own can't keep the lines of a longer task.
            ? textareaField(what, 'title', draft.title, 4, true, true)
            : field(what, 'title', draft.title, { required: true, autofocus: true, placeholder: kind === 'time' ? 'Check the disk is under 90% full and tell me if not' : 'Prepare a reading shortlist' }));
        const approval = h('button', { class: 'button primary', type: 'submit' }, approvalLabel());
        if (kind === 'time') {
            const repeatField = selectField('Repeat', 'repeat', REPEATS, repeat);
            repeatField.addEventListener('change', () => { repeat = REPEATS.find((item) => item.value === valueOf(form, 'repeat'))?.value ?? 'once'; render(); document.getElementById('field-repeat')?.focus(); });
            form.append(repeatField);
            if (repeat === 'once')
                form.append(h('div', { class: 'field-grid' }, field('Date', 'date', draft.date, { type: 'date', required: true }), field('Time', 'time', draft.time, { type: 'time', required: true })));
            else if (repeat === 'minutes')
                form.append(selectField('Every', 'minutes', [...new Set(['5', '10', '15', '30', draft.minutes])].map((value) => ({ value, label: value === '1' ? '1 minute' : `${value} minutes` })), draft.minutes));
            else if (repeat === 'weekly')
                form.append(h('div', { class: 'field-grid' }, selectField('Day', 'day', DAYS, draft.day), field('Time', 'time', draft.time, { type: 'time', required: true })));
            else if (repeat === 'cron')
                form.append(field('Cron expression · minute hour day month weekday', 'cron', draft.cron, { required: true, placeholder: '0 8 * * 1-5' }));
            else
                form.append(field('Time', 'time', draft.time, { type: 'time', required: true }));
            form.append(h('p', { class: 'muted text-small' }, zone === here ? `Times are in ${zone}, this browser's time zone.` : `Times are in ${zone}, the time zone it was made in.`));
            if (editing !== undefined)
                form.append(...(editing.channels.length > 1 ? [selectField('Where its results go', 'channel', editing.channels.map((channel) => ({ value: channel.id, label: channel.label })), draft.channel), h('p', { class: 'muted text-small' }, 'A follow-up that a run of this has asked for already still goes where this went then.')] : [h('p', { class: 'muted text-small' }, `Where its results go: ${editing.channels.map((channel) => channel.label).join()}.`)]));
            form.append(h('p', { class: 'notice text-small' }, 'The timing and repeat above are the only work you authorize. Routine or unchanged results stay silent.'), approval);
        }
        else {
            form.append(field('Delivery timing', 'schedule', draft.schedule, { required: true, placeholder: 'When the chosen event arrives' }), selectField('Connected source', 'source', ctx.state.connectors.filter((item) => item.state === 'connected').map((item) => ({ value: item.name, label: item.name })), draft.source), selectField('Event', 'event', [{ value: 'Pull request opened', label: 'Pull request opened' }, { value: 'New message', label: 'New message' }, { value: 'File changed', label: 'File changed' }], draft.event));
            form.append(toggle('Repeat this schedule', recurring, (value) => { recurring = value; approval.textContent = approvalLabel(); }, 'Off means exactly one delivery, then the job is disabled.'), h('p', { class: 'notice text-small' }, 'The timing and recurrence above are the only work you authorize. Routine or unchanged results stay silent.'), approval);
        }
        const remember = (): void => {
            draft.title = valueOf(form, 'title');
            if (kind === 'time') {
                for (const name of ['date', 'time', 'minutes', 'day', 'cron', 'channel'] as const) {
                    if (form.elements.namedItem(name))
                        draft[name] = valueOf(form, name);
                }
            }
            else {
                draft.schedule = valueOf(form, 'schedule');
                draft.source = valueOf(form, 'source');
                draft.event = valueOf(form, 'event');
            }
        };
        form.addEventListener('input', remember);
        form.addEventListener('change', remember);
        form.addEventListener('submit', (event) => {
            event.preventDefault();
            if (saving)
                return;
            remember();
            if (draft.title.trim() === '') {
                say('Write what should happen first.');
                document.getElementById('field-title')?.focus();
                return;
            }
            problem.hidden = true;
            const timing = kind === 'time' ? composeWhen(repeat, draft) : { when: draft.schedule, words: draft.schedule };
            const save = async (from: Extract<ScheduleEditing, {
                kind: 'form';
            }>): Promise<void> => {
                // Until it's answered the form stays, as it was sent: what's typed is there to be saved again.
                wait(true);
                const saved = await from.save({ task: draft.title, when: timing.when, channel: draft.channel });
                wait(false);
                // Not made, or not known: the form says why itself, as it lies over the app's own notes.
                if (!saved.ok) {
                    say(saved.message);
                    return;
                }
                // Drawn first, so the closed form gives the keyboard to a card that stays.
                ctx.render();
                ref.close();
                ctx.toast(saved.message);
            };
            const wait = (on: boolean): void => {
                saving = on;
                ref.hold(on);
                form.setAttribute('aria-busy', String(on));
                approval.textContent = approvalLabel();
                for (const control of form.elements) {
                    if (control instanceof HTMLInputElement || control instanceof HTMLTextAreaElement)
                        control.readOnly = on;
                    else if (control instanceof HTMLSelectElement)
                        control.disabled = on;
                }
            };
            const submit = (): void => {
                if (editing !== undefined) {
                    void save(editing);
                    return;
                }
                const fields = { title: draft.title, kind, schedule: timing.when, recurring: repeats(), source: kind === 'hook' ? draft.source : '', event: kind === 'hook' ? draft.event : '' };
                void ctx.run(existing ? { type: 'job.update', id: existing.id, ...fields } : { type: 'job.create', ...fields }).then((result) => {
                    if (result.ok)
                        ref.close();
                });
            };
            if (repeats())
                ctx.dialogs.confirm('Approve recurring work?', `Run “${draft.title}” ${timing.words}${kind === 'time' ? ` (${zone})` : ''}, until you remove it. This is separate from approval for a single run.`, submit, { label: 'Approve recurrence' });
            else
                submit();
        });
        // Another repeat is another form: the keyboard stays on what changed it.
        replacePreservingFocus(body, form, problem);
    };
    // Its first field is there as it opens, so that's where the keyboard goes.
    render();
    const ref = ctx.dialogs.open(existing ? 'Edit schedule' : 'Arrange a useful result', body);
}
export function renderNotifications(ctx: AppContext): HTMLElement {
    if (ctx.state.mode === 'live')
        return liveNotifications(ctx);
    const page = h('div', { class: 'page notifications-page reading-wide', 'data-scroll': 'notifications' }, h('header', { class: 'page-header' }, h('h1', {}, 'Your daily digest'), button('Preferences', () => notificationPreferences(ctx), { icon: 'settings' })), h('p', { class: 'page-intro muted' }, `One edition around ${ctx.state.settings.digestTime}. Urgent items arrive on their own.`));
    const delivered = ctx.state.notifications.filter((item) => item.stage === 'delivered');
    page.append(h('h2', { class: 'feed-date' }, 'Wednesday, September 23'));
    for (const item of delivered)
        page.append(h('article', { class: `digest-card ${item.read ? 'read' : ''}`, 'data-motion': `note-${item.id}` }, h('header', {}, h('span', { class: 'row-icon' }, icon(item.urgent ? 'warning' : 'bell', 20)), h('h3', {}, item.title), h('time', { class: 'tiny muted' }, item.time)), h('p', {}, item.text), h('div', { class: 'action-row' }, item.evidenceId ? button('Open evidence', () => ctx.openThread(item.evidenceId ?? ''), { icon: 'file', variant: 'ghost' }) : null, item.offer ? button(item.offer, () => { void ctx.run({ type: 'notification.answer', id: item.id }); ctx.navigate('chat'); }, { variant: 'primary' }) : null, !item.read ? button('Mark read', () => { void ctx.run({ type: 'notification.read', id: item.id }, true); }, { icon: 'check', variant: 'ghost' }) : pill('Read'))));
    const candidates = ctx.state.notifications.filter((item) => item.stage === 'candidate');
    const staging = h('details', { class: 'digest-staging' }, h('summary', {}, `${candidates.length} verified candidate awaiting the next quiet moment`), ...candidates.map((item) => infoRow(item.title, item.text, 'clock')), h('p', { class: 'muted text-small' }, 'Producer → verified candidate → daily composer → delivery ledger. No duplicate delivery is created from an already delivered item.'));
    page.append(staging, h('h2', { class: 'section-heading' }, 'Delivery ledger'), h('div', { class: 'ledger' }, ...delivered.map((item) => h('div', {}, h('time', {}, item.time), h('span', {}, item.title), pill(item.urgent ? 'Urgent · sent alone' : 'Daily edition')))));
    return page;
}
export function notificationPreferences(ctx: AppContext): void {
    const settings = ctx.state.settings;
    const form = h('form', { class: 'stack' }, field('Daily edition time', 'time', settings.digestTime, { type: 'time', required: true }), h('div', { class: 'field-grid' }, field('Quiet hours begin', 'start', settings.quietStart, { type: 'time' }), field('Waking hours begin', 'end', settings.quietEnd, { type: 'time' })), field('Daily allowance', 'allowance', String(settings.dailyAllowance), { type: 'number', min: 1, max: 10 }), h('p', { class: 'muted text-small' }, 'Regular editions wait for waking hours and a quiet moment. Urgent items go immediately and alone. No-op updates stay silent.'), h('button', { class: 'button primary', type: 'submit' }, 'Save preferences'));
    const ref = ctx.dialogs.open('Notification preferences', form);
    form.addEventListener('submit', (event) => {
        event.preventDefault();
        void ctx.run({ type: 'settings.digest', time: valueOf(form, 'time'), start: valueOf(form, 'start'), end: valueOf(form, 'end'), allowance: Number(valueOf(form, 'allowance')) }).then((result) => {
            if (result.ok)
                ref.close();
        });
    });
}
