// The owner's pause (WO-070) in the app: a note on every page while
// Hatchling is paused, with the switch to resume, and what pausing or
// resuming came to. Only the broker says whether it's paused; the app
// never guesses.
import type { AppContext } from './context.js';
import { h } from '../components/dom.js';
import { button, toggle, chosenLine } from '../components/ui.js';
import { AWAY_CHOICES, awaySaid, missedNote, pausedNote } from '../session/setup.js';
import type { AwayAfterView, PauseOutcome, PauseView, SetupPort } from '../session/setup.js';
import { HIDDEN_TASK } from '../session/attention.js';
import { withCommands } from '../components/commands.js';
import { isConnected } from '../features/connection/standing.js';
import { applied, chosenIn, choiceForm } from '../features/settings/choice.js';
import type { Choice, Unapplied } from '../features/settings/choice.js';
/** What pausing holds back, as Settings says it. */
const SWITCH_HOLDS = 'Schedules, follow-ups and background work wait, and any of them running stops. Your chat still answers.';
/** What the away pause holds back, as Settings says it, and how the owner's own pause takes its place. */
const AWAY_SWITCH_HOLDS = 'Hatchling paused itself while you were away. Schedules you marked to keep running still run; everything else waits. Pause everything to hold those too.';
/** What the away setting does, as Settings says it. */
const AWAY_SAYS = 'Only what you do counts as being here: a message, a decision or a change, in this app or at Hatchling’s command line. Reading a page doesn’t, nor does a channel’s message or anything Hatchling does. Schedules you marked to keep running still run.';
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
        return title === undefined || title === HIDDEN_TASK ? 'Scheduled work' : `“${title}”`;
    };
}
/** Ports with a pause or resume in flight: a second click waits for none and asks nothing. */
const asking = new WeakSet<SetupPort>();
/** Asks `port` once at a time; none when it was already asking. */
async function once(port: SetupPort, ask: (port: SetupPort) => Promise<PauseOutcome>): Promise<PauseOutcome | null> {
    if (asking.has(port))
        return null;
    asking.add(port);
    try {
        return await ask(port);
    }
    finally {
        asking.delete(port);
    }
}
/** What's said when no answer came: it may have been done. */
function unconfirmed(ctx: AppContext, detail: string, more: string): void {
    ctx.dialogs.open('Not confirmed', h('p', {}, ...withCommands(`${detail} ${more}`)), 'confirm-dialog');
}
/** Pauses Hatchling, and says so only when it couldn't, or can't say. */
export async function pauseHatchling(ctx: AppContext): Promise<void> {
    const port = ctx.setup;
    if (port === undefined)
        return;
    const outcome = await once(port, asked => asked.pause());
    if (outcome === null)
        return;
    if (outcome.kind === 'failed')
        ctx.dialogs.open('Hatchling isn’t paused', h('p', {}, ...withCommands(outcome.detail)), 'confirm-dialog');
    else if (outcome.kind === 'uncertain')
        unconfirmed(ctx, outcome.detail, 'Whether Hatchling is paused shows here once it’s read again.');
    ctx.render();
}
/** Resumes Hatchling, and says what was due while it was paused, none of which ran. */
export async function resumeHatchling(ctx: AppContext): Promise<void> {
    const port = ctx.setup;
    if (port === undefined)
        return;
    // Named before resuming: a one-shot that missed its fire is gone after.
    const name = namer(ctx);
    const outcome = await once(port, asked => asked.resume());
    if (outcome === null)
        return;
    if (outcome.kind === 'failed')
        ctx.dialogs.open('Hatchling is still paused', h('p', {}, ...withCommands(outcome.detail)), 'confirm-dialog');
    else if (outcome.kind === 'uncertain')
        unconfirmed(ctx, outcome.detail, 'Whether Hatchling is still paused shows here once it’s read again. If it resumed, what it missed came only in its answer, and none of it ran.');
    else if (outcome.kind === 'resumed')
        ctx.dialogs.open('Hatchling is running again', h('p', {}, missedNote(outcome.missed, name)), 'confirm-dialog');
    ctx.render();
}
/** Sets after how long without the owner Hatchling pauses itself, and says so only when it couldn't, or can't say. Whether it's set. */
export async function setAway(ctx: AppContext, after: AwayAfterView): Promise<boolean> {
    const port = ctx.setup;
    if (port === undefined)
        return false;
    const outcome = await port.setAway(after);
    if (outcome.kind === 'failed')
        ctx.dialogs.open('The setting didn’t change', h('p', {}, ...withCommands(outcome.detail)), 'confirm-dialog');
    else if (outcome.kind === 'uncertain')
        unconfirmed(ctx, outcome.detail, 'Settings shows the setting as Hatchling has it now.');
    ctx.render();
    return outcome.kind === 'set';
}
/** Ports with an away setting in flight: a second save asks nothing. */
const saving = new WeakSet<SetupPort>();
/** Settings' choice of after how long away Hatchling pauses itself (WO-070), `after` being what's set. */
function awayChoice(ctx: AppContext, after: AwayAfterView, refresh: () => void, unapplied: Unapplied): HTMLElement {
    // Days set elsewhere, at the command line, are offered among the rest.
    const days = [...new Set([...AWAY_CHOICES, after].filter((choice): choice is number => choice !== 'never'))].sort((a, b) => a - b);
    const choices: readonly AwayAfterView[] = [...days, 'never'];
    const label = 'Pause by itself when I’ve been away';
    const choice: Choice = { key: 'away', current: String(after), unapplied };
    const value = chosenIn(choice, choices.map(String));
    // Picking saves nothing: a keyboard stepping through the choices would set each in turn, Never among them.
    const select = h('select', { name: 'away-after', id: 'field-away-after', 'aria-label': label, 'aria-describedby': 'away-after-says' }, chosenLine(), ...choices.map(each => h('option', { value: String(each), selected: String(each) === value }, awaySaid(each))));
    const save = (chosen: string): void => {
        const port = ctx.setup;
        if (port === undefined || saving.has(port))
            return;
        saving.add(port);
        void setAway(ctx, chosen === 'never' ? 'never' : Number(chosen)).finally(() => { saving.delete(port); }).then((isSet) => {
            if (isSet)
                applied(choice, chosen);
            refresh();
        });
    };
    return choiceForm(choice, {
        className: 'away-choice', label: 'Choose when Hatchling pauses itself', button: 'Save', id: 'save-away-after', name: 'away-after', value,
        field: h('label', { class: 'form-field' }, h('span', {}, label), select), isSet: 'This is saved already. Choose another first.', apply: save,
    }, h('details', { class: 'more-said', id: 'away-says' }, h('summary', {}, 'What counts as being away'), h('p', { id: 'away-after-says' }, AWAY_SAYS)));
}
/** The note every page shows while Hatchling is paused: none while it isn't. */
export function pauseNote(ctx: AppContext): HTMLElement | null {
    const said = pausedNote(pauseOf(ctx));
    if (said === null)
        return null;
    const copy = h('div', { class: 'setup-notice-copy' }, h('strong', {}, said.title), h('p', {}, said.note));
    return h('section', { class: 'connector-conversation-banner pause-notice', role: 'status', 'aria-label': 'Paused' }, copy, button('Resume', () => { void resumeHatchling(ctx); }, { variant: 'primary' }));
}
/**
 * Settings' switch for the pause (WO-070): everything that runs without the
 * owner held back at once, and lifted; `refresh` redraws Settings after.
 * `quiet` is what it says instead of why it isn't read, when the page already does.
 */
export function pauseSwitch(ctx: AppContext, refresh: () => void, quiet: string | null = null, unapplied: Unapplied = new Map()): HTMLElement {
    const setup = ctx.setup?.current();
    let control: HTMLElement;
    if (setup?.kind === 'read' && setup.setup.paused?.by === 'away')
        // The owner's own pause takes the away one's place, and holds what that spared.
        control = h('div', { class: 'data-row' }, h('div', {}, h('strong', {}, 'Paused while you were away'), h('p', { class: 'data-description' }, AWAY_SWITCH_HOLDS)), button('Pause everything', () => { void pauseHatchling(ctx).then(refresh); }, { variant: 'ghost' }), button('Resume', () => { void resumeHatchling(ctx).then(refresh); }, { variant: 'ghost' }));
    else if (setup?.kind === 'read')
        control = toggle('Pause everything that runs without you', pauseOf(ctx) !== null, (on) => { void (on ? pauseHatchling(ctx) : resumeHatchling(ctx)).then(refresh); }, SWITCH_HOLDS);
    else if (quiet !== null && !isConnected(ctx))
        control = h('p', { class: 'muted' }, quiet);
    else if (setup?.kind === 'failed')
        // Pausing and resuming don't need what couldn't be read: both stay the owner's.
        control = h('div', { class: 'data-row' }, h('div', {}, h('strong', {}, quiet === null ? 'Hatchling couldn’t say whether it’s paused' : 'Whether it’s paused isn’t known'), h('p', { class: 'data-description' }, ...withCommands(quiet === null ? `${setup.detail} ${SWITCH_HOLDS}` : SWITCH_HOLDS))), button('Pause', () => { void pauseHatchling(ctx).then(refresh); }, { variant: 'ghost' }), button('Resume', () => { void resumeHatchling(ctx).then(refresh); }, { variant: 'ghost' }));
    else
        control = h('p', {}, 'Reading whether Hatchling is paused…');
    const away = setup?.kind === 'read' && setup.setup.away !== null ? awayChoice(ctx, setup.setup.away, refresh, unapplied) : null;
    return h('section', { class: 'general-section' }, h('h3', { id: 'general-pause', tabindex: -1 }, 'Pause'), h('div', { class: 'settings-group' }, control, away));
}
