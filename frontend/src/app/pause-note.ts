// The owner's pause (WO-070) in the app: a note on every page while
// Hatchling is paused, with the switch to resume, and what pausing or
// resuming came to. Only the broker says whether it's paused; the app
// never guesses.
import type { AppContext } from './context.js';
import { h } from '../components/dom.js';
import { button, toggle } from '../components/ui.js';
import { missedNote, pausedNote } from '../session/setup.js';
import type { PauseView } from '../session/setup.js';
/** What pausing holds back, as Settings says it. */
const PAUSE_HOLDS = 'Schedules, follow-ups and background work wait, and any of them running stops. Your chat still answers.';
/** Hatchling's pause, as last read: none while it isn't paused, or before it's been read. */
export function pauseOf(ctx: AppContext): PauseView | null {
    const setup = ctx.setup?.current();
    return setup?.kind === 'read' ? setup.setup.paused : null;
}
/** What a schedule is called, for the owner: its task when they wrote it. */
function namer(ctx: AppContext): (scheduleId: string) => string {
    const titles = new Map(ctx.state.jobs.map(job => [job.id, job.title]));
    return scheduleId => {
        const title = titles.get(scheduleId);
        return title === undefined || title.startsWith('Scheduled work') ? 'Scheduled work' : `“${title}”`;
    };
}
/** Pauses Hatchling, and says so only when it couldn't. */
export async function pauseHatchling(ctx: AppContext): Promise<void> {
    const port = ctx.setup;
    if (port === undefined)
        return;
    const outcome = await port.pause();
    if (outcome.kind === 'failed')
        ctx.dialogs.open('Hatchling isn’t paused', h('p', {}, outcome.detail), 'confirm-dialog');
    ctx.render();
}
/** Resumes Hatchling, and says what was due while it was paused, none of which ran. */
export async function resumeHatchling(ctx: AppContext): Promise<void> {
    const port = ctx.setup;
    if (port === undefined)
        return;
    // Named before resuming: a one-shot that missed its fire is gone after.
    const name = namer(ctx);
    const outcome = await port.resume();
    if (outcome.kind === 'failed')
        ctx.dialogs.open('Hatchling is still paused', h('p', {}, outcome.detail), 'confirm-dialog');
    else if (outcome.kind === 'resumed')
        ctx.dialogs.open('Hatchling is running again', h('p', {}, missedNote(outcome.missed, name)), 'confirm-dialog');
    ctx.render();
}
/** The note every page shows while Hatchling is paused: none while it isn't. */
export function pauseNote(ctx: AppContext): HTMLElement | null {
    const said = pausedNote(pauseOf(ctx));
    if (said === null)
        return null;
    const copy = h('div', { class: 'setup-notice-copy' }, h('strong', {}, said.title), h('p', {}, said.note));
    return h('section', { class: 'connector-conversation-banner pause-notice', role: 'status', 'aria-label': 'Paused' }, copy, button('Resume', () => { void resumeHatchling(ctx); }, { variant: 'primary' }));
}
/** Settings' switch for the pause (WO-070): everything that runs without the owner held back at once, and lifted; `refresh` redraws Settings after. */
export function pauseSwitch(ctx: AppContext, refresh: () => void): HTMLElement {
    const setup = ctx.setup?.current();
    let control: HTMLElement;
    if (setup?.kind === 'read')
        control = toggle('Pause everything that runs without you', pauseOf(ctx) !== null, (on) => { void (on ? pauseHatchling(ctx) : resumeHatchling(ctx)).then(refresh); }, PAUSE_HOLDS);
    else if (setup?.kind === 'failed')
        // Pausing and resuming don't need what couldn't be read: both stay the owner's.
        control = h('div', { class: 'data-row' }, h('div', {}, h('strong', {}, 'Hatchling couldn’t say whether it’s paused'), h('p', { class: 'data-description' }, `${setup.detail} ${PAUSE_HOLDS}`)), button('Pause', () => { void pauseHatchling(ctx).then(refresh); }, { variant: 'ghost' }), button('Resume', () => { void resumeHatchling(ctx).then(refresh); }, { variant: 'ghost' }));
    else
        control = h('p', {}, 'Reading whether Hatchling is paused…');
    return h('section', { class: 'general-section' }, h('h3', {}, 'Pause'), h('div', { class: 'settings-group' }, control));
}
