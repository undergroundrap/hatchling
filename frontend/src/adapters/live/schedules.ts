// The owner's scheduled work, as the broker keeps it: listed when the
// connection opens and after each change, created from the schedule form, and
// cancelled from its card. The list is the broker's, never this app's guess.
//
// The form writes its timing in one fixed form (see `whenSpec`), in the
// browser's own time zone, and a schedule is given the grants this connection
// holds: the ones a chat message's run gets, which the welcome named.
import type { CommandResult, ScheduledJob } from '../../protocol/models.js';
import type { AttentionAction, AttentionItem, AttentionPort, AttentionView, NextRun, RunningNow, RunNote, ScheduledScript, ScheduleListView, ScriptText } from '../../session/attention.js';
import { HIDDEN_HOOK, HIDDEN_TASK, SCHEDULES_LIST, SCHEDULES_UNREAD_ID } from '../../session/attention.js';
import { KEEPS_RUNNING, PAUSES_WHEN_AWAY } from '../../session/setup.js';
import { siteShown } from '../../session/site.js';
import type { Answer, LiveClient, Refusal } from './client.js';
import { Reading } from './reading.js';
import { endWords, failuresWords, NOT_SHOWN, STOPS_AFTER } from './scripts.js';
import { count } from './text.js';
import type { HeldFire, HeldHook, ParkedSummary, ScheduleGrant, ScheduleNote, ScheduleOp, ScheduleRefusal, ScheduleResult, ScheduleRun, ScheduleSpec, ScheduleSummary, StoppedRun, UiAction } from './protocol/generated.js';
const CREATED = 'Scheduled. Its results arrive in this chat.';
const CANCELLED = 'Removed. It won’t run again.';
const GONE = 'This schedule was already gone.';
/** Why a schedule's run wasn't stopped. */
const NOT_STOPPED: Readonly<Record<Refusal, string>> = {
    not_connected: 'Hatchling isn’t connected, so the run goes on.',
    bad_request: 'Hatchling couldn’t tell which run that was, so nothing was stopped.',
    unavailable: 'Hatchling can’t stop it right now, so the run goes on.',
    not_granted: 'Only you can stop a schedule’s run, from your own app.',
};
/** Why the note of where a schedule's run got to wasn't cleared. */
const NOT_CLEARED: Readonly<Record<Refusal, string>> = {
    not_connected: 'Hatchling isn’t connected, so the note is still there.',
    bad_request: 'Hatchling couldn’t tell which note that was, so nothing was cleared.',
    unavailable: 'Hatchling can’t clear it right now, so the note is still there.',
    not_granted: 'Only you can clear a schedule’s note, from your own app.',
};
/** A keep-running mark the broker didn't find: gone, or not one whose task the owner wrote. */
const NOT_MARKABLE = 'Only a schedule whose task you wrote can keep running while you’re away, and this one isn’t, or is gone.';
/** A keep-running mark refused this connection. */
const NOT_THE_OWNERS = 'Only you can choose what keeps running while you’re away, from your own app, and only while scheduling is on.';
export const OFF = 'Hatchling has no scheduler: the operator has not turned scheduled work on.';
const FAILED = "Hatchling couldn't change its schedules, so nothing changed. `hatchling-broker doctor`, run as root, checks the install.";
export const UNCONFIRMED = 'Hatchling answered with something else, so the change is not confirmed. Check the list again.';
/** A schedule request this connection hasn't the grants for. */
export const NOT_GRANTED = 'This connection may not change schedules.';
const DAYS = ['sun', 'mon', 'tue', 'wed', 'thu', 'fri', 'sat'] as const;
const DAY_NAMES = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'] as const;
/** Why the broker refused a schedule, in words. */
export const REFUSED: Readonly<Record<ScheduleRefusal, string>> = {
    'exceeds-grants': 'This connection may not give a schedule those permissions.',
    'missing-timezone': 'The schedule needs a time zone.',
    'unknown-timezone': 'Hatchling doesn’t know this browser’s time zone.',
    'invalid-spec': 'That timing never happens. Check the time and repeat.',
    'not-in-future': 'That time has passed, or doesn’t exist here (a daylight-saving change). Pick a later one.',
    'channel-not-granted': 'This connection may not post in the chat, so it can’t schedule work.',
    'bad-task': 'Say what should happen, in fewer words.',
    'too-many-grants': 'This connection holds more permissions than one schedule may carry.',
    full: 'Hatchling keeps as many schedules as it can. Remove one first.',
    'unknown-source': 'Hatchling can’t watch that source.',
    'max-followup-depth': 'This schedule can’t start another.',
    'followup-taken': 'This schedule can’t start another.',
    'bad-delay': 'That delay is out of range.',
};
/** The browser's IANA time zone. */
export function browserTimeZone(): string {
    return Intl.DateTimeFormat().resolvedOptions().timeZone;
}
/**
 * The schedule form's timing, `text`, as the broker's spec in time zone `tz`, or a
 * sentence saying what's wrong. The form writes one of:
 * `once 2026-11-04 08:00`, `every 5 minutes`, `daily 08:00`, `weekdays 08:00`,
 * `weekly mon 08:00`, or `cron <five fields>`.
 */
export function whenSpec(text: string, tz: string): ScheduleSpec | string {
    const words = text.trim().split(/\s+/);
    const clock = (value: string | undefined): [
        number,
        number
    ] | undefined => {
        const match = /^([01]\d|2[0-3]):([0-5]\d)$/.exec(value ?? '');
        return match ? [Number(match[1]), Number(match[2])] : undefined;
    };
    const cron = (expr: string): ScheduleSpec => ({ every: 'cron', expr, tz });
    const [kind, first, second] = words;
    switch (kind) {
        case 'once': {
            const at = clock(second);
            if (words.length !== 3 || !/^\d{4}-\d{2}-\d{2}$/.test(first ?? '') || at === undefined)
                return 'Pick a date and a time.';
            return { every: 'once', at: `${first}T${second}`, tz };
        }
        case 'every': {
            const minutes = Number(first);
            if (words.length !== 3 || second !== 'minutes' || !Number.isInteger(minutes) || minutes < 1 || minutes > 59)
                return 'Repeat every 1 to 59 minutes.';
            return cron(minutes === 1 ? '* * * * *' : `*/${minutes} * * * *`);
        }
        case 'daily':
        case 'weekdays': {
            const at = clock(first);
            if (words.length !== 2 || at === undefined)
                return 'Pick a time.';
            return cron(`${at[1]} ${at[0]} * * ${kind === 'daily' ? '*' : '1-5'}`);
        }
        case 'weekly': {
            const day = DAYS.findIndex(name => name === first);
            const at = clock(second);
            if (words.length !== 3 || day < 0 || at === undefined)
                return 'Pick a day and a time.';
            return cron(`${at[1]} ${at[0]} * * ${day}`);
        }
        case 'cron':
            if (words.length !== 6)
                return 'A cron expression has five fields: minute, hour, day of month, month and day of week.';
            return cron(words.slice(1).join(' '));
        default:
            return 'Pick when it should happen.';
    }
}
/** `spec` as the form writes its timing (see `whenSpec`): one the form has no words for, as its cron. */
export function whenText(spec: ScheduleSpec): string {
    // The form takes no seconds.
    if (spec.every === 'once')
        return `once ${spec.at.slice(0, 16).replace('T', ' ')}`;
    const fields = spec.expr.split(' ');
    const at = (index: number): string => fields[index] ?? '';
    const [minute, hour, dom, month, dow] = [at(0), at(1), at(2), at(3), at(4)];
    if (fields.length === 5 && dom === '*' && month === '*') {
        const step = /^\*(?:\/(\d+))?$/.exec(minute);
        if (step && hour === '*' && dow === '*')
            return `every ${step[1] ?? '1'} minutes`;
        if (/^\d+$/.test(minute) && /^\d+$/.test(hour)) {
            const time = `${hour.padStart(2, '0')}:${minute.padStart(2, '0')}`;
            const day = /^[0-6]$/.test(dow) ? DAYS[Number(dow)] : undefined;
            if (dow === '*' || dow === '1-5')
                return `${dow === '*' ? 'daily' : 'weekdays'} ${time}`;
            if (day !== undefined)
                return `weekly ${day} ${time}`;
        }
    }
    return `cron ${spec.expr}`;
}
/** `spec` in words: the form's own timings read back, any other cron as itself. */
export function describeWhen(spec: ScheduleSpec): string {
    const zone = ` (${spec.tz})`;
    if (spec.every === 'once')
        return `Once, ${spec.at.replace('T', ' at ')}${zone}`;
    const text = whenText(spec);
    const [kind, first = '', time = ''] = text.split(' ');
    switch (kind) {
        case 'every': return `${first === '1' ? 'Every minute' : `Every ${first} minutes`}${zone}`;
        case 'daily': return `Every day at ${first}${zone}`;
        case 'weekdays': return `Weekdays at ${first}${zone}`;
        case 'weekly': return `Every ${DAY_NAMES[DAYS.findIndex(day => day === first)]} at ${time}${zone}`;
        default: return `${text}${zone}`;
    }
}
/**
 * The time before `at` that `spec` was planned for, both in milliseconds: none
 * where the form's own timings don't say it, as for one that runs once. Days
 * are counted on this browser's clock, `here`, so that one of 23 or 25 hours
 * is; in another time zone it isn't said.
 */
export function plannedBefore(spec: ScheduleSpec, at: number, here: string): number | null {
    if (spec.every === 'once')
        return null;
    const every = /^\*(?:\/(\d+))? \* \* \* \*$/u.exec(spec.expr);
    if (every !== null) {
        const minutes = Number(every[1] ?? 1);
        // Counted anew each hour: 25 minutes apart, then 10.
        return minutes > 0 && 60 % minutes === 0 ? at - minutes * 60000 : null;
    }
    const dow = /^\d+ \d+ \* \* (\*|1-5|[0-6])$/u.exec(spec.expr)?.[1];
    if (dow === undefined || spec.tz !== here)
        return null;
    const day = new Date(at);
    day.setDate(day.getDate() - (dow === '*' ? 1 : dow !== '1-5' ? 7 : day.getDay() === 1 ? 3 : 1));
    return day.getTime();
}
/** What `grants` let a scheduled run do, in words. */
export function grantsInWords(grants: readonly ScheduleGrant[]): string {
    if (grants.length === 0)
        return 'May do nothing beyond answering';
    // A store's grants read as one phrase, where the first of them stood,
    // said once all of them are known.
    const memory = new Map<string, string[]>();
    let keepsGoals = false;
    const phrases: (string | (() => string))[] = [];
    for (const grant of grants) {
        switch (grant.grant) {
            case 'channel-send':
                phrases.push(grant.channel === 'local' ? 'post in this chat' : grant.channel === 'feed' ? 'post on your Feed page' : `post on ${grant.channel}`);
                break;
            case 'egress':
                phrases.push(`reach ${siteShown(grant.destination)}`);
                break;
            case 'vault':
                phrases.push(`${grant.action} the secret ${grant.name}`);
                break;
            case 'memory': {
                const verb = MEMORY_VERBS[grant.action] ?? grant.action;
                const verbs = memory.get(grant.scope);
                if (verbs !== undefined) {
                    verbs.push(verb);
                    break;
                }
                const said = [verb];
                memory.set(grant.scope, said);
                phrases.push(() => `${inList(said)} ${grant.scope === 'user' ? 'things about you' : `${grant.scope} memory`}`);
                break;
            }
            case 'goals':
                if (!phrases.includes(goalsPhrase))
                    phrases.push(goalsPhrase);
                keepsGoals ||= !grant.action.startsWith('query-');
                break;
        }
    }
    function goalsPhrase(): string {
        return keepsGoals ? 'keep your goals and their tracking' : 'read your goals';
    }
    return `May ${phrases.map(phrase => (typeof phrase === 'string' ? phrase : phrase())).join(', ')}`;
}
/** How many of a schedule's permissions this app isn't shown, as a sentence after another: the owner took them out of the settings since, so a run won't have them. Nothing when it's shown them all. */
function takenOut(summary: ScheduleSummary): string {
    const count = summary.grants_not_shown ?? 0;
    if (count === 0)
        return '';
    return count === 1
        ? ' 1 of its permissions was taken out of Hatchling’s settings, so a run won’t have it.'
        : ` ${count} of its permissions were taken out of Hatchling’s settings, so a run won’t have them.`;
}
/** What a run of `summary` may do, in words, and how much of it was taken out since. */
function limitOf(summary: ScheduleSummary): string {
    const taken = takenOut(summary);
    if (summary.script)
        return `Runs a script you approved, with no AI, for ${summary.script.limit_secs} seconds at most. ${grantsInWords(summary.grants)}${taken === '' ? '' : `.${taken}`}`;
    return taken === '' ? grantsInWords(summary.grants) : `${grantsInWords(summary.grants)}.${taken}`;
}
/** What each memory action does, as a verb. */
const MEMORY_VERBS: Readonly<Record<string, string>> = { write: 'remember', recall: 'recall', remove: 'forget', 'context-append': 'note', 'context-read': 'read notes of' };
/** `items` as an English list: a, b and c. */
function inList(items: readonly string[]): string {
    return items.length < 2 ? items.join('') : `${items.slice(0, -1).join(', ')} and ${items.at(-1)}`;
}
/** Whether `seconds`, a broker timestamp, is a time at all. */
const isPlanned = (seconds: number): boolean => Number.isFinite(seconds) && seconds > 0;
/** A broker timestamp in Unix seconds, on the person's clock. */
function localTime(seconds: number): string {
    if (!isPlanned(seconds))
        return 'Not scheduled';
    return new Date(seconds * 1000).toLocaleString(undefined, { weekday: 'short', month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
}
/** Why a held schedule waits for the owner, and what they can do, in words. */
function heldDetail(held: HeldFire): string {
    if (held.stopped === true)
        return held.started
            ? 'Hatchling stopped a run of this: it tried to send a saved secret. It won’t run again until you look. Run it again, or mark it resolved to let its schedule go on.'
            : 'A run that asked for this was stopped, by you or by Hatchling. This waits for you. Run it now, or mark it resolved to skip it.';
    return held.started
        ? 'A run was cut short when Hatchling stopped: what it did isn’t known. Look, then mark it resolved, or run it again.'
        : 'A run was due when Hatchling stopped, and didn’t start. Run it now, or mark it resolved to skip it.';
}
/** Why work that starts on an event waits for the owner: only a run stopped for a secret holds it. `title` is the name of the schedule `id`; `unlisted` says that it starts after one that isn't listed. */
function hookDetail(hook: HeldHook, title: (id: string) => string, unlisted: boolean): string {
    const stopped = 'Hatchling stopped a run of this: it tried to send a saved secret.';
    if (unlisted)
        return `${stopped} It starts after a schedule that isn’t in your list. If it’s gone, this won’t start again. Mark it resolved to clear it.`;
    const event = hook.source.source === 'channel-message'
        ? hook.source.channel === 'local' ? 'a message in this chat' : `a message on ${hook.source.channel}`
        : `the end of a run of “${title(hook.source.schedule_id)}”`;
    return `${stopped} It starts on ${event}, and won’t start again until you look. Mark it resolved to let it start again.`;
}
/** What's shown when Hatchling can't read some of what's scheduled: nothing to do about it here. */
const unread = (id: string, title: string, detail: string): AttentionItem => ({ id, title, detail: `${detail} \`hatchling-broker doctor\`, run as root, says what to do.`, when: '', result: null, actions: [] });
const SCHEDULES_UNREAD = unread(SCHEDULES_UNREAD_ID, 'Your schedules', 'Hatchling can’t read its schedules, so none of them runs, and nothing that starts on an event does.');
const HOOKS_UNREAD = unread('unread:hooks', 'Work that starts on an event', 'Hatchling can’t read what’s set to start on an event, so none of it runs.');
/** The same, on the schedule's card. */
function heldBriefly(held: HeldFire): string {
    if (held.stopped !== true)
        return 'A run was cut short when Hatchling stopped: it waits for you';
    return held.started
        ? 'Hatchling stopped a run that tried to send a saved secret: it waits for you'
        : 'A run that asked for this was stopped: it waits for you';
}
/** What the card says of a script's last run: when it was over, how it ended, and how many failed in a row. */
function lastRan(summary: ScheduleSummary): string {
    const script = summary.script;
    if (!script?.last)
        return '';
    const failures = failuresWords(script.failures ?? 0);
    return `${localTime(script.last.at)} · ${endWords(script.last)}${failures === '' ? '' : ` · ${failures}`}`;
}
/** Why a script is stopped, by its `failures` in a row: with too few of them to stop it, it came back from a backup. */
const stoppedDetail = (failures: number): string => failures < STOPS_AFTER
    ? 'It came back from a backup, and you may have removed it since, so it’s stopped. If you don’t want it, remove it.'
    : `Its script failed ${count(failures, 'time', 'times')} in a row, so it’s stopped. Your chat has what each run said.`;
/** Whether `summary` waits for the owner: held, or a script that’s stopped. */
const waitsForOwner = (summary: ScheduleSummary): boolean => Boolean(summary.held) || summary.script?.stopped === true;
/** A listed schedule as the app's card shows it. */
export function jobOf(summary: ScheduleSummary): ScheduledJob {
    return {
        id: summary.id,
        title: summary.task ?? HIDDEN_TASK,
        kind: 'time',
        schedule: describeWhen(summary.when),
        recurring: summary.when.every === 'cron',
        limit: limitOf(summary),
        source: '',
        event: '',
        goalId: null,
        health: waitsForOwner(summary) ? 'errored' : 'ok',
        // The broker says when one last ran for a script alone: nothing is shown for any other.
        lastRun: summary.held ? heldBriefly(summary.held) : lastRan(summary),
        nextRun: summary.held ? 'Held' : summary.script?.stopped === true ? 'Stopped' : localTime(summary.next_due),
    };
}
/** Why a run didn't start, where that's no fault of the install, by the broker's own words for it. Any other of its reasons isn't shown: it may have an error's words in it. */
const NOT_STARTED: ReadonlyMap<string, string> = new Map([
    ['Hatchling was paused before this run started.', 'It didn’t start: Hatchling was paused.'],
    ["It ran a script, and an older Hatchling lost which. So it's off your schedule: to have it run again, ask the agent to put the script on the schedule.", 'It ran a script, and an older Hatchling lost which. So it’s off your schedule: to have it run again, ask the agent to put the script on the schedule.'],
]);
/** What the broker keeps of a run whose calls to its model were turned away each time: its own words, whole. Any other reason a run failed for may have an error's words in it. */
const TURNED_AWAY = /^It was tried (?:again, and its calls were turned away again|\d{1,10} times, and its calls were turned away each time): a limit on them was used up\.$/u;
/** What a kept result's reason means, in words; the record's own words otherwise. A failure is kept whether the chat could be told of it or not, and which it was isn't said. */
function parkedDetail(parked: ParkedSummary): {
    detail: string;
    result: string | null;
} {
    if (parked.reason === 'the run failed')
        return { detail: `It didn’t finish. ${TURNED_AWAY.test(parked.text) ? parked.text : 'The chat said why when it happened, unless that couldn’t be told there.'}`, result: null };
    if (parked.reason === 'the run did not start')
        return { detail: NOT_STARTED.get(parked.text) ?? 'It didn’t start. `hatchling-broker doctor`, run as root, checks the install.', result: null };
    if (parked.reason.startsWith('delivery failed'))
        return { detail: 'Its result couldn’t be delivered when it finished. Here it is.', result: parked.text };
    // Anything else was kept with what the run answered: it's the owner's to read.
    return { detail: `Kept: ${parked.reason}.`, result: parked.text };
}
/** The lists of what waits for the owner, as the page names one that couldn't be read. */
const LISTS = { all: SCHEDULES_LIST, kept: 'the results kept for you', hooks: 'what starts on an event' };
/** Whether the schedules' names can be told: not read yet since the app connected, all read, some not, or there's no scheduler. */
export type ScheduleNames = ScheduleListView | 'off';
/**
 * Whether Hatchling, having answered `action` with `result`, let go of some of
 * where schedules' runs got to, or may have: what was deleted may be in them,
 * or they're another model's.
 */
export function letsGoOfNotes(action: UiAction, result: Answer): boolean {
    if (result.result === 'refused')
        return false;
    if (action.action === 'manage_said')
        return action.op.op === 'forget_all' || (action.op.op === 'keep' && !action.op.on);
    if (action.action === 'new_conversation')
        return action.forget === true;
    if (action.action === 'manage_memory')
        return action.op.op === 'forget' || (action.op.op === 'save_document' && !(result.result === 'memory' && result.outcome.result === 'would_save'));
    if (action.action === 'manage_review')
        return action.op.op === 'decide' && action.op.approve;
    return action.action === 'set_model' || action.action === 'switch_model_server';
}
export class LiveSchedules implements AttentionPort {
    readonly #client: LiveClient;
    readonly #changed: () => void;
    readonly #nextId: () => string;
    readonly #zone: () => string;
    #jobs: readonly ScheduledJob[] = [];
    /** The runs going on now, and the schedules whose last run the owner stopped, as last read. */
    #runs: {
        readonly running: readonly ScheduleRun[];
        readonly stopped: readonly StoppedRun[];
    } = { running: [], stopped: [] };
    /** Reads of them begun: the last one says what's so. */
    #runReads = 0;
    /** Where schedules' runs got to, as last read, and whether the broker said it can't read that. */
    #notes: {
        readonly kept: readonly ScheduleNote[];
        readonly isUnread: boolean;
    } = { kept: [], isUnread: false };
    /** Reads of them begun: the last one says what's so. */
    #noteReads = 0;
    #summaries: readonly ScheduleSummary[] = [];
    #parked: readonly ParkedSummary[] = [];
    #hooks: readonly HeldHook[] = [];
    /** Whether the broker said it can't read its schedules, and what starts on an event. */
    #unread = { schedules: false, hooks: false };
    #listed: ScheduleListView = 'unread';
    #view: AttentionView = 'unread';
    /** The lists of what waits that couldn't be read, as last asked. */
    #missing: readonly string[] = [];
    #named: ScheduleNames = 'unread';
    /** When the list of them that's here was asked for, by this device's clock and by the page's count of time. */
    #asked = { device: 0, page: 0 };
    readonly #reading = new Reading();
    /** Reads begun: the last one says what's so, and one it overtook nothing. */
    #reads = 0;
    #ready = false;
    /** `zone` is the time zone the form's times are in: the browser's, unless a test says. */
    constructor(client: LiveClient, changed: () => void, nextId: () => string, zone: () => string = browserTimeZone) {
        this.#client = client;
        this.#changed = changed;
        this.#nextId = nextId;
        this.#zone = zone;
        client.subscribe(() => this.#watch());
    }
    /** The schedules this connection may see, in the broker's order. */
    jobs(): readonly ScheduledJob[] {
        return this.#jobs.map(job => {
            const stopped = this.#runs.stopped.find(({ schedule_id }) => schedule_id === job.id);
            return stopped === undefined ? job : { ...job, lastRun: `${localTime(stopped.due)}: you stopped it` };
        });
    }
    /** Ask the broker which runs go on now. One it doesn't answer leaves what it last said. */
    async readRuns(): Promise<void> {
        const read = ++this.#runReads;
        const reply = await this.#client.request(this.#nextId(), { action: 'list_schedule_runs' });
        if (read !== this.#runReads || reply.kind !== 'answered' || reply.result.result !== 'schedule_runs')
            return;
        this.#runs = reply.result;
        this.#changed();
    }
    running(id: string): RunningNow | undefined {
        const run = this.#ready ? this.#runs.running.find(({ schedule_id }) => schedule_id === id) : undefined;
        return run && { run: run.run, since: localTime(run.since) };
    }
    async stopRun(id: string, run: string): Promise<CommandResult> {
        const reply = await this.#client.request(this.#nextId(), { action: 'stop_schedule_run', schedule_id: id, run });
        if (reply.kind !== 'answered')
            return { ok: false, message: reply.detail };
        const { result } = reply;
        if (result.result === 'refused')
            return { ok: false, message: NOT_STOPPED[result.reason] };
        // It's over, whether or not the list can be read again.
        if (result.result === 'schedule_run_stopped' || result.result === 'schedule_run_over')
            this.#runs = { ...this.#runs, running: this.#runs.running.filter(one => one.run !== run) };
        await this.readRuns();
        if (result.result === 'schedule_run_stopped')
            return { ok: true, message: 'Stopped.' };
        return result.result === 'schedule_run_over' ? { ok: true, message: 'That run was already over.' } : { ok: false, message: 'Hatchling answered with something else, so the stop isn’t confirmed.' };
    }
    /** Ask the broker for every page of where schedules' runs got to. One it doesn't answer leaves what it last said. */
    async readNotes(): Promise<void> {
        const read = ++this.#noteReads;
        const kept: ScheduleNote[] = [];
        let after: string | null = null;
        do {
            const reply = await this.#client.request(this.#nextId(), { action: 'list_schedule_notes', after });
            if (read !== this.#noteReads || reply.kind !== 'answered' || reply.result.result !== 'schedule_notes')
                return;
            if (reply.result.unread) {
                this.#notes = { kept: [], isUnread: true };
                this.#changed();
                return;
            }
            kept.push(...reply.result.notes);
            after = reply.result.next ?? null;
        } while (after !== null);
        this.#notes = { kept, isUnread: false };
        this.#changed();
    }
    /** Hatchling may have let go of some of them: none is shown till they're read anew. */
    async notesGone(): Promise<void> {
        this.#notes = { kept: [], isUnread: false };
        this.#changed();
        await this.readNotes();
    }
    note(id: string): RunNote | undefined {
        const note = this.#notes.kept.find(({ schedule_id }) => schedule_id === id);
        return note && { text: note.text, at: localTime(note.at), isCut: note.cut };
    }
    notesUnread(): boolean {
        return this.#notes.isUnread;
    }
    async clearNote(id: string): Promise<CommandResult> {
        const reply = await this.#client.request(this.#nextId(), { action: 'clear_schedule_note', schedule_id: id });
        if (reply.kind !== 'answered')
            return { ok: false, message: reply.detail };
        const { result } = reply;
        if (result.result === 'refused')
            return { ok: false, message: NOT_CLEARED[result.reason] };
        const isCleared = result.result === 'schedule_note_cleared';
        // It's gone, whether or not the list can be read again.
        if (isCleared)
            this.#notes = { ...this.#notes, kept: this.#notes.kept.filter(({ schedule_id }) => schedule_id !== id) };
        await this.readNotes();
        if (isCleared)
            return { ok: true, message: 'Cleared.' };
        return { ok: false, message: result.result === 'schedule_note_not_cleared' ? 'Hatchling couldn’t clear the note. Its schedule may be gone: open this page again to see. If it’s still there, `hatchling-broker doctor`, run as root, checks the install.' : 'Hatchling answered with something else, so the clear isn’t confirmed.' };
    }
    listed(): ScheduleListView {
        return this.#listed;
    }
    /** Whether the schedules were read since the app connected, every one of them: one that isn't among them is gone. */
    named(): ScheduleNames {
        return this.#named;
    }
    isOff(): boolean {
        return this.#named === 'off';
    }
    /** The same, as the broker listed them. */
    summaries(): readonly ScheduleSummary[] {
        return this.#summaries;
    }
    /** Ask the broker for every page of the list, of what it kept for the owner, and of what's on hold that starts on an event. One it can't read hides neither of the others, nor what it said of it before. */
    refresh(): Promise<void> {
        return this.#reading.start(this.#read());
    }
    async retry(): Promise<boolean> {
        await this.#reading.join(() => this.refresh());
        return this.#listed === 'read' && !this.#unread.hooks && this.#missing.length === 0;
    }
    async #read(): Promise<void> {
        const read = ++this.#reads;
        const asked = { device: Date.now(), page: performance.now() };
        let summaries: ScheduleSummary[] = [];
        const cannot = { schedules: false, hooks: false };
        let after: string | null = null;
        for (;;) {
            const outcome = await this.#ask(after === null ? { op: 'list' } : { op: 'list', after });
            if (outcome?.result === 'schedule-error') {
                // What was shown stays, and is said to be unread.
                summaries = [...this.#summaries];
                cannot.schedules = true;
                break;
            }
            if (outcome?.result !== 'listed') {
                if (read !== this.#reads)
                    return;
                // What was shown stays. With no scheduler there is nothing of it to wait, but its list wasn't read.
                const isOff = outcome?.result === 'denied';
                const [view, named] = isOff ? ['read', 'off'] as const : ['failed', 'failed'] as const;
                const missing = isOff ? [] : [LISTS.all];
                const isNews = this.#listed !== 'failed' || this.#view !== view || this.#named !== named || this.#missing.join() !== missing.join();
                if (isOff) {
                    this.#summaries = this.#summaries.map(summary => ({ ...summary, held: null }));
                    [this.#parked, this.#hooks, this.#unread] = [[], [], { schedules: false, hooks: false }];
                }
                this.#listed = 'failed';
                this.#named = named;
                this.#missing = missing;
                this.#view = view;
                if (isNews)
                    this.#changed();
                return;
            }
            summaries.push(...outcome.schedules);
            if (typeof outcome.next !== 'string')
                break;
            after = outcome.next;
        }
        let parked: ParkedSummary[] = [];
        const missing: string[] = [];
        after = null;
        for (;;) {
            const outcome = await this.#ask(after === null ? { op: 'list-parked' } : { op: 'list-parked', after });
            // A connection that may list schedules but not what was kept
            // still shows its schedules, and what it kept as last read.
            if (outcome?.result !== 'parked') {
                missing.push(LISTS.kept);
                parked = [...parked, ...this.#parked.filter(kept => !parked.some(({ id }) => id === kept.id))];
                break;
            }
            parked.push(...outcome.parked);
            if (typeof outcome.next !== 'string')
                break;
            after = outcome.next;
        }
        let hooks: HeldHook[] = [];
        after = null;
        for (;;) {
            const outcome = await this.#change(after === null ? { op: 'list-held-hooks' } : { op: 'list-held-hooks', after });
            if (typeof outcome === 'string') {
                // A connection that may not list them isn't told of them. No
                // answer says nothing of them: what was shown stays.
                if (outcome !== NOT_GRANTED) {
                    missing.push(LISTS.hooks);
                    [hooks, cannot.hooks] = [[...this.#hooks], this.#unread.hooks];
                }
                break;
            }
            // The last page of some that can be read may end this way too.
            if (outcome.result !== 'held-hooks') {
                cannot.hooks = outcome.result === 'schedule-error';
                if (cannot.hooks && !hooks.length)
                    hooks = [...this.#hooks];
                break;
            }
            hooks.push(...outcome.hooks);
            if (typeof outcome.next !== 'string')
                break;
            after = outcome.next;
        }
        if (read !== this.#reads)
            return;
        this.#summaries = summaries;
        this.#asked = asked;
        this.#jobs = summaries.map(jobOf);
        this.#parked = parked;
        this.#hooks = hooks;
        this.#unread = cannot;
        this.#listed = this.#named = cannot.schedules ? 'failed' : 'read';
        this.#missing = missing;
        this.#view = missing.length ? 'failed' : 'read';
        this.#changed();
        // What changed a schedule, or a run that's over, may have changed these too.
        void this.readNotes();
    }
    view(): AttentionView {
        return this.#view;
    }
    missing(): readonly string[] {
        return this.#missing;
    }
    /** Read it again, unless it's being read. */
    opened(): void {
        if (this.#ready && !this.#reading.isUnderWay)
            void this.refresh();
    }
    /** Whether `hook` starts after a schedule that isn't listed: removed, or one this connection isn't shown. Not said while the schedules can't be read. */
    #unlisted(hook: HeldHook | undefined): boolean {
        const source = hook?.source;
        return source?.source === 'schedule-run-finished' && !this.#unread.schedules && !this.#summaries.some(summary => summary.id === source.schedule_id);
    }
    /** When `summary` runs after "Run again" has run it: at its times, or at its one time while that's ahead. */
    #thenAgain(summary: ScheduleSummary): string {
        if (summary.when.every !== 'once')
            return ', and then at its times';
        return summary.next_due * 1000 > (this.#client.time() ?? Date.now()) ? ', and then at its time' : '';
    }
    /** What can't be read, then runs held for the owner, cut short by a stop or stopped for a secret, then what's on hold that starts on an event, then results kept: each with what the owner can do. */
    items(): readonly AttentionItem[] {
        const title = (scheduleId: string): string => this.#jobs.find(job => job.id === scheduleId)?.title ?? 'Scheduled work';
        const held = this.#summaries.flatMap(summary => summary.held
            ? [{ id: `held:${summary.id}`, title: jobOf(summary).title, detail: `${heldDetail(summary.held)}${takenOut(summary)}`, when: localTime(summary.held.due), result: null, actions: ['retry', 'resolve'] } satisfies AttentionItem]
            : summary.script?.stopped === true
                ? [{ id: `stopped:${summary.id}`, title: jobOf(summary).title, detail: `${stoppedDetail(summary.script.failures ?? 0)} Run again runs it now${this.#thenAgain(summary)}.`, when: '', result: null, actions: ['retry'] } satisfies AttentionItem]
                : []);
        const hooks = this.#hooks.map(hook => ({ id: `hook:${hook.id}`, title: HIDDEN_HOOK, detail: hookDetail(hook, title, this.#unlisted(hook)), when: '', result: null, actions: ['resolve'] } satisfies AttentionItem));
        const kept = this.#parked.map(parked => ({ id: `parked:${parked.id}`, title: title(parked.schedule_id), ...parkedDetail(parked), when: localTime(parked.due), actions: ['dismiss'] } satisfies AttentionItem));
        return [...(this.#unread.schedules ? [SCHEDULES_UNREAD] : []), ...(this.#unread.hooks ? [HOOKS_UNREAD] : []), ...held, ...hooks, ...kept];
    }
    /** Do `action` about the item `id`: run a held fire again, resolve it or what starts on an event, or dismiss a kept result. */
    async act(id: string, action: AttentionAction): Promise<CommandResult> {
        const [kind, target] = [id.slice(0, id.indexOf(':')), id.slice(id.indexOf(':') + 1)];
        const op: ScheduleOp | undefined = (kind === 'held' || kind === 'stopped') && action === 'retry' ? { op: 'retry', id: target }
            : (kind === 'held' || kind === 'hook') && action === 'resolve' ? { op: 'resolve', id: target }
                : kind === 'parked' && action === 'dismiss' ? { op: 'dismiss', id: target }
                    : undefined;
        if (op === undefined)
            return { ok: false, message: 'That can’t be done to this item.' };
        const goesOn = kind !== 'hook' ? this.#unread.schedules ? 'No schedule runs until Hatchling can read them all.' : 'Its schedule goes on as planned.'
            : this.#unread.schedules || this.#unread.hooks ? 'It won’t start until Hatchling can read everything that’s scheduled.'
                : this.#unlisted(this.#hooks.find(hook => hook.id === target)) ? 'If the schedule it starts after is gone, it won’t start again.'
                    : 'It starts again on its next event.';
        const outcome = await this.#change(op);
        if (typeof outcome === 'string')
            return { ok: false, message: outcome };
        const done: Partial<Record<ScheduleResult['result'], string>> = { retried: this.#unread.schedules ? 'It runs again once Hatchling can read all its schedules.' : 'Running it again now.', resolved: `Marked resolved. ${goesOn}`, dismissed: 'Dismissed.' };
        const message = done[outcome.result];
        if (message !== undefined || outcome.result === 'not-found') {
            this.#dealtWith(kind, target);
            await this.refresh();
            return message === undefined ? { ok: false, message: 'It was already dealt with.' } : { ok: true, message };
        }
        return { ok: false, message: this.#refusal(outcome) };
    }
    /** What was dealt with doesn't wait any more, even if the lists can't be read again. */
    #dealtWith(kind: string, target: string): void {
        if (kind === 'held')
            this.#summaries = this.#summaries.map(summary => summary.id === target ? { ...summary, held: null } : summary);
        if (kind === 'stopped')
            this.#summaries = this.#summaries.map(summary => summary.id === target && summary.script ? { ...summary, script: { ...summary.script, stopped: false, failures: 0 } } : summary);
        this.#hooks = this.#hooks.filter(hook => kind !== 'hook' || hook.id !== target);
        this.#parked = this.#parked.filter(parked => kind !== 'parked' || parked.id !== target);
    }
    /** Schedule `task` at the form's `when`, with this connection's grants, delivered to this chat. */
    async create(task: string, when: string): Promise<CommandResult> {
        const spec = whenSpec(when, this.#zone());
        if (typeof spec === 'string')
            return { ok: false, message: spec };
        const made = await this.make({ op: 'create', when: spec, task, grants: [...this.#client.grants()], channel: 'local' });
        return made.ok ? { ...made, message: CREATED } : made;
    }
    /** Make the schedule `op` asks for, and read the list again; the message is the caller's to give. */
    async make(op: ScheduleOp): Promise<CommandResult> {
        const outcome = await this.#change(op);
        if (typeof outcome === 'string')
            return { ok: false, message: outcome };
        if (outcome.result !== 'created')
            return { ok: false, message: this.#refusal(outcome) };
        await this.refresh();
        return { ok: true, message: '', id: outcome.id };
    }
    /** Cancel the schedule `id`: it won't run again. */
    async cancel(id: string): Promise<CommandResult> {
        const outcome = await this.#change({ op: 'cancel', id });
        if (typeof outcome === 'string')
            return { ok: false, message: outcome };
        switch (outcome.result) {
            case 'cancelled':
                await this.refresh();
                return { ok: true, message: CANCELLED };
            case 'not-found':
                await this.refresh();
                return { ok: false, message: GONE };
            default:
                return { ok: false, message: this.#refusal(outcome) };
        }
    }
    nextRun(id: string): NextRun | undefined {
        const summary = this.#listed === 'read' ? this.#summaries.find(listed => listed.id === id) : undefined;
        if (summary === undefined || waitsForOwner(summary) || !isPlanned(summary.next_due))
            return undefined;
        const at = summary.next_due * 1000;
        // The page's count may stand still while the device sleeps, and the device's clock may be set back: the longer of the two is the time since.
        const since = Math.max(performance.now() - this.#asked.page, Date.now() - this.#asked.device);
        const known = this.#client.time(), heardAt = this.#client.clock() - since;
        return {
            at,
            before: plannedBefore(summary.when, at, this.#zone()),
            now: known ?? Date.now(),
            byDevice: known === null,
            readAt: known === null ? this.#asked.device : heardAt,
            heardAt,
            once: summary.when.every === 'once',
        };
    }
    script(id: string): ScheduledScript | undefined {
        const script = this.#summaries.find(listed => listed.id === id)?.script;
        return script ? { file: script.path, isStopped: script.stopped ?? false } : undefined;
    }
    async readScript(id: string): Promise<ScriptText> {
        const reply = await this.#client.request(this.#nextId(), { action: 'read_schedule_script', id });
        const none = (why: string): ScriptText => ({ kind: 'none', why });
        if (reply.kind !== 'answered')
            return none(reply.detail);
        if (reply.result.result === 'refused')
            return none(reply.result.reason === 'not_granted' ? 'Only you can read a script back, from your own app.' : 'Hatchling couldn’t answer that. Try again.');
        if (reply.result.result !== 'schedule_script')
            return none('Hatchling answered with something else. Try again.');
        const { outcome } = reply.result;
        return outcome.result === 'script' ? { kind: 'script', text: outcome.text } : none(NOT_SHOWN[outcome.result]);
    }
    /** Whether the schedule `id` keeps running while the owner is away: none when it isn't listed, or its task isn't the owner's, so it can't be marked. */
    keepsRunning(id: string): boolean | undefined {
        const summary = this.#summaries.find(listed => listed.id === id);
        return typeof summary?.task === 'string' ? summary.keeps_running ?? false : undefined;
    }
    /** Mark the schedule `id` to keep running while Hatchling is paused for the owner's being away, or unmark it. */
    async keepRunning(id: string, on: boolean): Promise<CommandResult> {
        const outcome = await this.#change({ op: 'keep-running', id, on });
        if (typeof outcome === 'string') {
            // It may have been marked: the card shows what's kept, read again.
            await this.refresh();
            return { ok: false, message: outcome };
        }
        switch (outcome.result) {
            case 'keeps-running':
                await this.refresh();
                return { ok: true, message: outcome.on ? KEEPS_RUNNING : PAUSES_WHEN_AWAY };
            case 'not-found':
                await this.refresh();
                return { ok: false, message: NOT_MARKABLE };
            case 'denied':
                return { ok: false, message: NOT_THE_OWNERS };
            default:
                return { ok: false, message: this.#refusal(outcome) };
        }
    }
    #refusal(outcome: ScheduleResult): string {
        switch (outcome.result) {
            case 'refused': return REFUSED[outcome.reason];
            case 'denied': return OFF;
            case 'schedule-error': return FAILED;
            default: return UNCONFIRMED;
        }
    }
    /** Load the list each time the connection opens: what was read over an earlier one is what it last said, no more. */
    #watch(): void {
        const ready = this.#client.connection().kind === 'ready';
        if (ready && !this.#ready) {
            // What the last connection couldn't, this one may.
            if (this.#listed === 'failed')
                this.#listed = 'unread';
            [this.#view, this.#named, this.#missing] = ['unread', 'unread', []];
            this.#runs = { ...this.#runs, running: [] };
            void this.refresh();
            void this.readRuns();
        }
        this.#ready = ready;
    }
    /** The broker's answer to `op`, or a sentence when there was none. */
    async #change(op: ScheduleOp): Promise<ScheduleResult | string> {
        const reply = await this.#client.request(this.#nextId(), { action: 'manage_schedule', op });
        if (reply.kind !== 'answered')
            return reply.detail;
        if (reply.result.result === 'refused')
            return reply.result.reason === 'not_granted' ? NOT_GRANTED : 'Hatchling couldn’t answer that. Check the list again.';
        return reply.result.result === 'schedule' ? reply.result.outcome : UNCONFIRMED;
    }
    async #ask(op: ScheduleOp): Promise<ScheduleResult | undefined> {
        const outcome = await this.#change(op);
        return typeof outcome === 'string' ? undefined : outcome;
    }
}
