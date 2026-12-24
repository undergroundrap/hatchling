// Changing a schedule the owner wrote, where it is (WO-076). One message goes
// to the broker, with the schedule as the form was given it and as the owner
// wants it: the broker keeps the one schedule and what it may do, and answers
// that it's changed, or in one word why it isn't. The form keeps what was
// typed until it is.
import type { CommandResult } from '../../protocol/models.js';
import type { ScheduleEditing, ScheduleEditPort, SchedulePlan as FormPlan } from '../../session/schedule-edit.js';
import type { LiveClient } from './client.js';
import type { ScheduleChange, SchedulePlan, ScheduleRefusal, ScheduleSummary } from './protocol/generated.js';
import { FEED_PAGE } from './feed.js';
import { IDEAS_PAGE } from './ideas.js';
import type { LiveSchedules } from './schedules.js';
import { describeWhen, NOT_GRANTED, OFF, REFUSED, UNCONFIRMED, whenSpec, whenText } from './schedules.js';
const CHANGED = 'Changed.';
/** A run that was due when the time changed is still to come. */
const OWED = 'Changed. A run of it was due, so that one happens now, with what you changed. The new times follow.';
/** A script that failed too often, or came back from a backup: a new time starts nothing. */
const STILL_STOPPED = 'Changed. It’s still stopped, so it doesn’t run at that time yet: Run again starts it.';
const NOTHING_TO_CHANGE = 'You changed nothing, so it stays as it was.';
/** Paused, its one run was due: resuming would count that as missed and let it go, so it isn't told to wait for that. */
const ONE_RUN_DUE = 'Hatchling is paused and the one run of this was due, so it can’t be made to repeat. Give it a new date and time instead, or make a new schedule. Nothing was changed.';
const NOTHING_CHANGED = 'Nothing was changed.';
const WAITS = 'A run of this waits for you. Run it again or mark it resolved, then change it.';
const GONE = `This schedule has run or was removed since you opened it. ${NOTHING_CHANGED}`;
const UNREADABLE = `This schedule was changed since you opened it, and what it says now couldn’t be read. What you typed stays here: save it again once the app is connected. ${NOTHING_CHANGED}`;
/** The same change asked twice is made once, so it's safe to say. */
const NOT_ANSWERED = 'Hatchling didn’t say whether it was changed. What you typed stays here: once the app is connected, save it again. That’s safe if it was changed already.';
/** Why a schedule wasn't changed, for what the broker says in one word. */
const UNCHANGED: Readonly<Record<Exclude<ScheduleChange['result'], 'changed' | 'stale' | 'refused'>, string>> = {
    running: `A run of it is going now. What you typed stays here: save it again once that run has ended. ${NOTHING_CHANGED}`,
    answer_waits: `Its last run has ended, but its answer isn’t delivered yet. If Hatchling is paused, that waits until you resume. What you typed stays here: save it again once the answer has come. ${NOTHING_CHANGED}`,
    due_while_paused: `Hatchling is paused and a run of this is due, so its time can’t change until you resume. What it does and where its results go still can. ${NOTHING_CHANGED}`,
    held: `${WAITS} ${NOTHING_CHANGED}`,
    not_found: GONE,
    not_changeable: `This schedule can’t be changed here. ${NOTHING_CHANGED}`,
    off: OFF,
    // It may have been changed: a write can fail once it's in place.
    failed: 'Hatchling couldn’t save that for certain. What you typed stays here: save it again, which is safe if it was changed already. If it keeps failing, `hatchling-broker doctor`, run as root, checks the install.',
};
/** A place in words. */
const placeName = (channel: string): string => channel === 'local' ? 'This chat' : channel;
/** The start of `task`, for a sentence that quotes it. */
const quoted = (task: string): string => task.length > 80 ? `“${task.slice(0, 80)}…”` : `“${task}”`;
/** What `summary` says of a schedule that may be changed: none for one whose task isn't told, as it isn't the owner's. */
function planOf(summary: ScheduleSummary | undefined): SchedulePlan | undefined {
    return typeof summary?.task === 'string' ? { when: summary.when, task: summary.task, channel: summary.channel } : undefined;
}
/** Whether both say the same. */
const same = (one: SchedulePlan, other: SchedulePlan): boolean => one.task === other.task && one.channel === other.channel && describeWhen(one.when) === describeWhen(other.when);
export class ScheduleEdits implements ScheduleEditPort {
    readonly #client: Pick<LiveClient, 'grants' | 'request'>;
    readonly #schedules: Pick<LiveSchedules, 'summaries' | 'refresh'>;
    readonly #nextId: () => string;
    constructor(client: Pick<LiveClient, 'grants' | 'request'>, schedules: Pick<LiveSchedules, 'summaries' | 'refresh'>, nextId: () => string) {
        this.#client = client;
        this.#schedules = schedules;
        this.#nextId = nextId;
    }
    editing(id: string): ScheduleEditing | undefined {
        const summary = this.#listed(id);
        const opened = planOf(summary);
        if (summary === undefined || opened === undefined)
            return undefined;
        // What runs for a page is written for it: the Feed page changes its own.
        if (opened.channel === FEED_PAGE && opened.when.every === 'cron')
            return { kind: 'feed' };
        if (opened.channel === FEED_PAGE || opened.channel === IDEAS_PAGE)
            return undefined;
        if (summary.held)
            return { kind: 'waits', why: WAITS };
        const held = this.#client.grants().flatMap(grant => grant.grant === 'channel-send' ? [grant.channel] : []);
        // What a script prints is for the chat it was approved for: the broker moves it nowhere else.
        const places = summary.script ? [opened.channel] : [...new Set([opened.channel, ...held])].filter(channel => channel !== FEED_PAGE && channel !== IDEAS_PAGE);
        const form: FormPlan = { task: opened.task, when: whenText(opened.when), channel: opened.channel };
        // What the owner has last been told it says: a change is made from that.
        let was = opened;
        // Whether it may say something else by now: a change of it failed, or wasn't answered.
        let unsure = false;
        return {
            kind: 'form', ...form, zone: opened.when.tz, isScript: Boolean(summary.script), channels: places.map(channel => ({ id: channel, label: placeName(channel) })),
            save: async (change) => {
                // A timing left alone is sent as it was, not as the form reads it.
                const when = change.when === form.when ? opened.when : whenSpec(change.when, opened.when.tz);
                if (typeof when === 'string')
                    return { ok: false, message: when };
                const to = { when, task: change.task, channel: change.channel };
                const nothing = same(was, to);
                if (nothing && !unsure)
                    return { ok: true, message: NOTHING_TO_CHANGE };
                const saved = await this.#save(id, was, to);
                was = saved.now ?? was;
                unsure = saved.unsure === true;
                // It still says what it did: what may have changed it hadn't.
                return nothing && saved.said.ok ? { ok: true, message: NOTHING_TO_CHANGE } : saved.said;
            },
        };
    }
    /** Asks the broker to make `was` into `to`: what to say of it, what the schedule says now when that isn't `was`, and whether it may say something else that isn't known. */
    async #save(id: string, was: SchedulePlan, to: SchedulePlan): Promise<{
        said: CommandResult;
        now?: SchedulePlan;
        unsure?: true;
    }> {
        const no = (message: string): {
            said: CommandResult;
        } => ({ said: { ok: false, message } });
        const reply = await this.#client.request(this.#nextId(), { action: 'change_schedule', id, was, to });
        if (reply.kind !== 'answered')
            return reply.kind === 'unsent' ? no(reply.detail) : { ...no(NOT_ANSWERED), unsure: true };
        if (reply.result.result === 'refused' && reply.result.reason === 'not_granted')
            return no(NOT_GRANTED);
        if (reply.result.result !== 'schedule_change')
            return { ...no(UNCONFIRMED), unsure: true };
        const { outcome } = reply.result;
        await this.#schedules.refresh();
        switch (outcome.result) {
            case 'changed':
                return { said: { ok: true, message: this.#listed(id)?.script?.stopped === true ? STILL_STOPPED : outcome.owed ? OWED : CHANGED } };
            case 'refused':
                return no(`${this.#refused(outcome.reason, to)} ${NOTHING_CHANGED}`);
            case 'stale': {
                const now = planOf(this.#listed(id));
                if (now === undefined)
                    return { ...no(GONE), unsure: true };
                // The list as it was: it couldn't be read again.
                if (same(now, was))
                    return { ...no(UNREADABLE), unsure: true };
                return { ...no(`This schedule was changed since you opened it. It says ${quoted(now.task)} now. When: ${describeWhen(now.when)}. Where its results go: ${placeName(now.channel)}. What you typed stays here: save it again to put it in place of that.`), now };
            }
            case 'due_while_paused':
                return no(was.when.every === 'once' ? ONE_RUN_DUE : UNCHANGED.due_while_paused);
            case 'failed':
                return { ...no(UNCHANGED.failed), unsure: true };
            default:
                return no(UNCHANGED[outcome.result]);
        }
    }
    /** Why `to` was refused, in words: of the change, where a new schedule's wouldn't be true. */
    #refused(reason: ScheduleRefusal, to: SchedulePlan): string {
        switch (reason) {
            case 'channel-not-granted':
                return 'Hatchling may not post there. Pick another place.';
            case 'unknown-timezone':
                return `Hatchling doesn’t know the time zone this schedule was made in, ${to.when.tz}.`;
            default:
                return REFUSED[reason];
        }
    }
    #listed(id: string): ScheduleSummary | undefined {
        return this.#schedules.summaries().find(each => each.id === id);
    }
}
