// The scripts that schedules run (WO-079), in words: how a run of one went.
// What a script printed is in the chat alone: here there's only how much.
import { sizeWords } from '../../session/inbox.js';
import type { ScheduleScript, ScriptRan } from './protocol/generated.js';
import { count } from './text.js';
/** Whether a run that ended as `end` failed, as the broker counts it. */
export const hasFailed = (end: ScriptRan['end']): boolean => end.how !== 'done' && end.how !== 'busy';
/** Whether a run that ended as `end` ever started: one that didn't ran nothing, and has printed nothing. */
export const hasRun = (end: ScriptRan['end']): boolean => end.how !== 'busy' && end.how !== 'not-started';
/** How a run ended, as a sentence without its full stop. */
export function endWords({ end, printed }: Pick<ScriptRan, 'end' | 'printed'>): string {
    const said = printed === 0 ? 'printed nothing' : `printed ${sizeWords(printed)}`;
    switch (end.how) {
        case 'done': return `Ran and ${said}`;
        case 'exited': return `Failed with exit code ${end.code} and ${said}`;
        case 'signaled': return `Ended by signal ${end.signal} and ${said}`;
        case 'out-of-time': return `Stopped at its time limit and ${said}`;
        case 'lost': return 'Cut short: the agent’s computer stopped';
        case 'not-started': return 'Didn’t start, so it did nothing';
        case 'busy': return 'Didn’t run: the agent’s computer was busy for an hour';
    }
}
/** How many failures in a row stop a script's schedule. One that's stopped with fewer came back from a backup. */
export const STOPS_AFTER = 3;
/** How many failures in a row a script's schedule has: nothing for none. */
export const failuresWords = (failures: number): string => failures === 0 ? '' : `${count(failures, 'failure', 'failures')} in a row`;
/** Why there's no script to show, for each answer that isn't one. */
export const NOT_SHOWN: Readonly<Record<Exclude<ScheduleScript['result'], 'script'>, string>> = {
    not_found: 'This schedule was removed, or runs no script.',
    changed: 'The copy you approved is missing or was changed, so it doesn’t run. Remove this schedule, and ask the agent for the script again.',
    failed: 'Hatchling couldn’t read the script. `hatchling-broker doctor`, run as root, checks the install.',
};
