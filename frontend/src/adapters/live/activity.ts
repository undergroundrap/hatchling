// The activity feed from the activity-monitor event contract (v0.1: the
// subagent lifecycle, and the local API's calls), mapped onto the existing
// activity views .
//
// One thread per parent run; the run is the main lane and each subagent gets
// its own lane. A subagent at work is a pending step, with no verdict; it
// becomes a row only when it ends, with the status the contract gives its
// ending. A kill is `interrupted`, never `failed`. Wording is the user's:
// no ids, hashes or raw arguments, and the child's own words (its progress
// notes, the parent's reason, a failure's detail) are quoted as untrusted text.
//
// The local API's calls are a thread of their own, one lane per
// caller and one row per call. A call records what kind of request it was and
// whether the API served it, never what it carried.
//
// Coding-harness runs are a thread of their own too, one lane per
// harness and one row per run: how it ended and how many files it changed.
// The pinned program and the brief are recorded by hash, never shown.
//
// Files the owner put in the agent's inbox are a thread of their own (WO-041),
// one row per file: the inbox's name for it, its size and how it ended. Never
// what it held, nor the owner's name for it.
//
// Each agent run's trail is a thread of its own: the tools the broker served
// it, each counted by how its uses ended, and its model calls. The broker
// recorded them as it answered, so they say what the run really did, whatever
// its answer says.
import type { ActionIcon, ActivityLane, ActivityRow, ActivityThread, RunningActivityStep, Verdict } from '../../protocol/models.js';
import { MAIN_CHAT, appChat } from './chat-id.js';
import type { ActivityEvent, AgentState, ApiRequest, ChatMessage, ChildFailure, ChildVerdict, Did, FileAnswer, FileInEnded, FileOutEnded, HarnessOutcome, ScriptRan, ToolRefusal, ToolTally, ToolUse } from './protocol/generated.js';
import { isLibraryName } from '../../session/inbox.js';
import { inWords } from '../../session/side-chats.js';
import { endWords, hasFailed, hasRun } from './scripts.js';
import { UNHEARD, between, clockTime, count, quoted } from './text.js';
interface Ending {
    readonly status: Verdict;
    readonly icon: ActionIcon;
    readonly at: string;
    readonly title: string;
    readonly subtitle: string;
    readonly report: string;
}
/** What a spawn event says: when, and what the subagent was given. */
interface Spawn {
    readonly at: string;
    readonly budget: number;
    readonly grants: number;
}
interface Child {
    readonly id: string;
    readonly ordinal: number;
    spawn: Spawn | null;
    note: string | null;
    stepsSpent: number;
    ending: Ending | null;
}
interface Run {
    readonly kind: 'run';
    readonly id: string;
    readonly startedAt: string;
    lastAt: string;
    readonly children: Map<string, Child>;
}
/** One local API call. */
interface Call {
    readonly id: string;
    readonly at: string;
    readonly request: ApiRequest;
    readonly served: boolean;
    readonly grants: number;
}
/** The calls of one caller, in arrival order. */
interface Caller {
    readonly name: string;
    readonly calls: Call[];
}
/** The local API's calls, one thread per run id. */
interface Calls {
    readonly kind: 'calls';
    readonly id: string;
    readonly startedAt: string;
    lastAt: string;
    readonly callers: Map<string, Caller>;
}
/** One coding-harness run. */
interface HarnessRun {
    readonly id: string;
    readonly at: string;
    readonly outcome: HarnessOutcome;
    readonly files: number;
}
/** The runs of one harness, in arrival order. */
interface Harness {
    readonly name: string;
    readonly runs: HarnessRun[];
}
/** The coding-harness runs, one thread per run id. */
interface Harnessed {
    readonly kind: 'harness';
    readonly id: string;
    readonly startedAt: string;
    lastAt: string;
    readonly harnesses: Map<string, Harness>;
}
/** One file sent into the agent's inbox, once it ended. */
interface Crossing {
    readonly id: string;
    readonly at: string;
    readonly name: string | null;
    readonly bytes: number;
    readonly ended: FileInEnded;
    /** By whose word it ended, where it waited for the owner's yes. */
    readonly answered: FileAnswer | null;
}
/** One file the agent began giving the owner, once it ended. */
interface Given {
    readonly id: string;
    readonly at: string;
    readonly name: string | null;
    readonly bytes: number;
    readonly ended: FileOutEnded;
    /** A folder's count of files, once kept; none for a file. */
    readonly files: number | null;
}
/** The files the agent began giving the owner, one thread per run. */
interface Handed {
    readonly kind: 'handed';
    readonly id: string;
    readonly startedAt: string;
    lastAt: string;
    readonly given: Given[];
}
/** A chat run Hatchling stopped while it answered, found as it came back (WO-044). */
interface Stopped {
    readonly kind: 'stopped';
    readonly id: string;
    readonly startedAt: string;
    lastAt: string;
    /** How many of its commands were lost: never what they were. */
    readonly lost: number;
}
/** A schedule's run its owner stopped, or that ended as its schedule was removed (#1584). */
interface Halted {
    readonly kind: 'halted';
    readonly id: string;
    readonly schedule: string;
    readonly isRemoved: boolean;
    readonly startedAt: string;
    lastAt: string;
}
/** A call with the agent that ended (WO-049): never what was said in it. */
interface Called {
    readonly kind: 'called';
    readonly id: string;
    /** When it ended: that's when it was written. */
    readonly startedAt: string;
    lastAt: string;
    readonly seconds: number;
}
/** One run of a script the owner approved for a schedule (WO-079): never what it printed. */
interface Scripted {
    readonly kind: 'script';
    readonly id: string;
    /** When it was over: that's when it was written. */
    readonly startedAt: string;
    lastAt: string;
    readonly sha256: string;
    readonly ran: ScriptRan;
}
/** The files sent into the agent's inbox, one thread per run id. */
interface Crossings {
    readonly kind: 'files';
    readonly id: string;
    readonly startedAt: string;
    lastAt: string;
    readonly crossings: Crossing[];
}
/** One run's trail, as the broker served it. */
interface Trail {
    readonly kind: 'trail';
    readonly id: string;
    readonly startedAt: string;
    readonly lastAt: string;
    readonly chat: boolean;
    /** The chat it answered in, when it's a chat's run: one from before it named its chat is the main one's. */
    readonly chatId: string;
    /** The run's cell: its trace is kept by it (WO-060). */
    readonly cell: string;
    readonly tools: readonly ToolTally[];
    /** How many of the owner's earlier messages its searches were given (WO-081). */
    readonly given: number;
    /** The other chats it was given something from, as the owner let its chat (#1494): by the app's ids. */
    readonly from: readonly string[];
    /** Why uses were refused or failed, in the broker's own words (v20, #834). */
    readonly refusals: readonly ToolRefusal[];
    readonly modelCalls: number;
    readonly modelCallsRefused: number;
    readonly peakInputTokens: number;
    readonly outputTokens: number;
}
/** What each tool does, in the user's words. */
const TOOLS: Readonly<Record<ToolUse, string>> = {
    goals_read: 'Read your goals',
    goals_write: 'Changed your goals',
    memory_recall: 'Looked in your memory',
    memory_propose: 'Asked to remember something',
    memory_write: 'Wrote to memory',
    schedule_read: 'Listed scheduled work',
    schedule_write: 'Changed scheduled work',
    schedule_propose: 'Asked to schedule something',
    hook: 'Set up a hook',
    idea_suggest: 'Suggested an idea',
    web_search: 'Searched the web',
    web_page: 'Read a web page',
    browser: 'Used the browser',
    message_read: 'Read messages',
    message_send: 'Sent a message',
    subagent: 'Worked with a subagent',
    skill: 'Used a skill',
    vault: 'Used the vault',
    artifact: 'Worked on a build',
    space: 'Used a shared space',
    network: 'Made a network request',
    room: 'Used its computer',
};
/** What a run is doing as the broker serves it: each tool, said while it is in use, in the three words a status has. */
const DOING: Readonly<Record<ToolUse, string>> = {
    goals_read: 'Reading your goals',
    goals_write: 'Changing your goals',
    memory_recall: 'Recalling your memory',
    memory_propose: 'Asking to remember',
    memory_write: 'Writing to memory',
    schedule_read: 'Listing scheduled work',
    schedule_write: 'Changing scheduled work',
    schedule_propose: 'Asking to schedule',
    hook: 'Setting a hook',
    idea_suggest: 'Suggesting an idea',
    web_search: 'Searching the web',
    web_page: 'Reading a page',
    browser: 'Using the browser',
    message_read: 'Reading messages',
    message_send: 'Sending a message',
    subagent: 'Working with subagents',
    skill: 'Using a skill',
    vault: 'Using the vault',
    artifact: 'Making a build',
    space: 'Using a space',
    network: 'Making a request',
    room: 'Using its computer',
};
/** What a run is doing while it waits for its model's reply. */
const THINKING = 'Thinking';
/** What it's doing while the model's server on this machine loads it (#775): two words, as a status says it. */
function loadingWords(model: string): string {
    return `Loading ${model}`;
}
/** What it's doing once the model's server turned its call away for too many requests (#1066). */
const BUSY = 'Model busy, waiting';
/** What a run is doing before the broker has said: its first step hasn't started. */
const WORKING = 'Working on it';
const COMPACT = new Intl.NumberFormat('en', { notation: 'compact', maximumFractionDigits: 1 });
/** How a tool's uses ended, in a few words: `2 done · 1 refused`. */
export function endings(tally: ToolTally): string {
    const parts = [[tally.done, 'done'], [tally.asked, 'asked you'], [tally.refused, 'refused'], [tally.failed, 'failed']] as const;
    return parts.filter(([value]) => value > 0).map(([value, what]) => `${value} ${what}`).join(' · ');
}
/**
 * What an answer's line says its run did, from the broker's record alone, so
 * it can be read against what the answer claims: `wrote 29 files and ran 2
 * commands (1 failed) in its computer · gave you 1 item`. Past what Hatchling
 * tells apart, the files and the failures are at least what's said. A script
 * changed after its last command is said too (WO-073), and which commands
 * that leaves out: git may run a hook. It never says that one was tested. Empty when it did none.
 */
export function didWords(did: Did): string {
    const least = did.more === true ? 'at least ' : '';
    const failed = did.commands_failed === 0 && did.more !== true ? '' : ` (${least}${did.commands_failed} failed)`;
    const unrun = did.unrun ?? 0;
    const inside = [
        ...(did.files === 0 ? [] : [`wrote ${least}${count(did.files, 'file', 'files')}`]),
        ...(did.commands === 0 ? [] : [`ran ${count(did.commands, 'command', 'commands')}${failed}`]),
    ].join(' and ');
    const said = [
        ...(inside === '' ? [] : [`${inside} in its computer`]),
        ...(unrun === 0 ? [] : [`changed ${least}${count(unrun, 'script', 'scripts')}, and after that ran no command there${did.commands === 0 ? '' : ' but git and simple ones like cat'}`]),
        ...(did.handed_over === 0 ? [] : [`gave you ${count(did.handed_over, 'item', 'items')}`]),
    ];
    return said.join(' · ');
}
/** What an answer's line adds when its run turned its model's thinking off (#876). */
export const THINKING_OFF = 'Written with thinking off';
/**
 * The line under an answer: the tools its run used, as Hatchling served them,
 * and, when the run turned its model's thinking off after it had thought,
 * that this answer was written without it (#876). What it did outside itself
 * comes first (WO-053), and how many of the owner's earlier messages it was
 * given goes with the look in memory that found them (WO-081). Last is what
 * other chats it was given something from, by their names in `from` (#1494):
 * some of that is given as the run starts, before any tool. So is how many of
 * its own answers in other chats it was given a piece of, and from which.
 */
export function trailLine(tools: readonly ToolTally[], thinkingOff = 0, did?: Did, given = 0, from: readonly string[] = [], answers = 0, answeredIn: readonly string[] = []): string {
    const done = did === undefined ? '' : didWords(did);
    const also = [
        ...(from.length === 0 ? [] : [`Given something from ${inWords(from)}.`]),
        ...(answers === 0 ? [] : [`Given ${answers} of its earlier answers, from ${inWords(answeredIn)}.`]),
    ].join(' ');
    const used = also === '' ? usedLine(tools, thinkingOff > 0, given) : `${tools.length === 0 ? `Used no tools.${thinkingOff > 0 ? ` ${THINKING_OFF}.` : ''}` : `${usedLine(tools, thinkingOff > 0, given)}.`} ${also}`;
    return done === '' ? used : `Did: ${done}. ${used}`;
}
/** How many of the owner's earlier messages a run's searches gave it (WO-081), as part of the look in memory that found them; empty with none. */
function givenWords(tool: ToolTally['tool'], given: number): string {
    return tool !== 'memory_recall' || given === 0 ? '' : given === 1 ? '1 earlier message of yours' : `${given} earlier messages of yours`;
}
function usedLine(tools: readonly ToolTally[], off: boolean, given: number): string {
    if (tools.length === 0)
        return off ? `Used no tools: this answer came from the model alone. ${THINKING_OFF}.` : 'Used no tools: this answer came from the model alone.';
    const said = tools.map(tally => {
        const found = givenWords(tally.tool, given);
        const what = `${TOOLS[tally.tool]}${found === '' ? '' : `, given ${found}`}`;
        return tally.refused + tally.failed === 0 ? what : `${what} (${endings(tally)})`;
    });
    return `Used: ${[...said, ...(off ? [THINKING_OFF] : [])].join(' · ')}`;
}
/**
 * A tool's row: answered, refused or failed, as the broker served it, and
 * why any was refused or failed, as the broker said it (#834).
 */
function toolRow(trail: Trail, laneId: string, tally: ToolTally): ActivityRow {
    const what = TOOLS[tally.tool];
    const served = tally.done + tally.asked;
    const status: Verdict = tally.refused + tally.failed === 0 ? 'success' : served === 0 ? 'failed' : 'partial';
    const found = givenWords(tally.tool, trail.given);
    const said = `${endings(tally)}${found === '' ? '' : ` · given ${found}`}`;
    const why = trail.refusals.filter(refusal => refusal.tool === tally.tool).map(refusal => refusal.reason);
    const subtitle = why.length === 0 ? said : `${said}: ${why.join('; ')}`;
    const because = why.length === 0 ? '' : ` Why, as Hatchling said it: ${why.join('; ')}.`;
    return { id: `${trail.id}:${tally.tool}`, workId: `${trail.id}:${tally.tool}`, laneId, title: what, subtitle, icon: status === 'success' ? 'check' : 'warning', report: `${what}: ${said}.${because} Hatchling counted each use as it answered it, never from what the agent said.`, startedAt: trail.startedAt, endedAt: trail.lastAt, durationMs: null, outputFailed: status === 'failed', status, phase: 'action' };
}
/** The row of the other chats a run was given something from, by their names, each of them (#1494). */
function fromRow(trail: Trail, laneId: string, called: (chatId: string) => string): ActivityRow {
    const from = inWords(trail.from.map(called), trail.from.length);
    return { id: `${trail.id}:from`, workId: `${trail.id}:from`, laneId, title: 'Was given something from other chats', subtitle: from, icon: 'check', report: `The run was given something from ${from}, as you let its chat use that. Hatchling counted each as it gave it, never from what the agent said.`, startedAt: trail.startedAt, endedAt: trail.lastAt, durationMs: null, outputFailed: false, status: 'success', phase: 'action' };
}
/** The model's row: its calls, the largest prompt, and any it was refused. */
function modelRow(trail: Trail, laneId: string): ActivityRow {
    const calls = count(trail.modelCalls, 'model call', 'model calls');
    const refused = trail.modelCallsRefused === 0 ? '' : ` · ${trail.modelCallsRefused} held back by a limit or budget`;
    const subtitle = trail.modelCalls === 0 ? `No model call answered${refused}` : `${calls} · largest prompt ${COMPACT.format(trail.peakInputTokens)} tokens${refused}`;
    const room = trail.modelCalls === 0 ? '' : ` Its largest prompt was ${trail.peakInputTokens} tokens, which is how full the model's context got; it wrote ${trail.outputTokens} tokens in all.`;
    const limit = trail.modelCallsRefused === 0 ? '' : ` Hatchling held back ${count(trail.modelCallsRefused, 'call', 'calls')}: a usage limit was reached, your limits or what's counted toward them couldn't be read, or the run's token budget was spent.`;
    const status: Verdict = trail.modelCallsRefused === 0 ? 'success' : 'partial';
    return { id: `${trail.id}:model`, workId: `${trail.id}:model`, laneId, title: 'Called the model', subtitle, icon: status === 'success' ? 'check' : 'warning', report: `The run made ${calls}, as the model server reported them.${room}${limit}`, startedAt: trail.startedAt, endedAt: trail.lastAt, durationMs: null, outputFailed: false, status, phase: 'action' };
}
function projectTrail(trail: Trail, called: (chatId: string) => string): ActivityThread {
    const laneId = `${trail.id}:agent`;
    const used = trail.tools.length;
    const summary = used === 0 ? trail.from.length > 0 ? 'Used no tools, and was given something from other chats.' : 'Used no tools: everything in its answer came from the model alone.' : `Used ${count(used, 'tool', 'tools')}, as Hatchling served them: ${trail.tools.map(tally => TOOLS[tally.tool].toLowerCase()).join(', ')}.`;
    return {
        id: trail.id,
        ...(trail.chat ? { chatId: trail.chatId } : {}),
        name: trail.chat ? 'What the chat run did' : 'What background work did',
        subtitle: `${count(used, 'tool', 'tools')} · ${count(trail.modelCalls, 'model call', 'model calls')}`,
        statusTitle: 'Trail recorded',
        state: 'completed',
        verdict: null,
        summary,
        finishMessage: summary,
        time: clockTime(trail.lastAt),
        startedAt: trail.startedAt,
        endedAt: trail.lastAt,
        evidenceArtifactId: null,
        lanes: [{ id: laneId, name: 'Main agent', parentId: null, rows: [...trail.tools.map(tally => toolRow(trail, laneId, tally)), ...(trail.from.length === 0 ? [] : [fromRow(trail, laneId, called)]), modelRow(trail, laneId)] }],
        pendingSteps: [],
    };
}
/** One thing the owner asked in the chat, and the agent's answer once it came. */
interface Task {
    readonly kind: 'task';
    readonly id: string;
    /** The app's id of the chat it was asked in. */
    readonly chatId: string;
    readonly startedAt: string;
    lastAt: string;
    readonly ask: string;
    answer: string | null;
    /** Whether the agent is done with it, though no answer to it is known: it was stopped, it failed, or its answer didn't come this way. */
    isOver: boolean;
    /** The step its run last started, as the broker said: a tool, or its model. */
    step: ToolUse | 'model' | null;
    /** The model its run waits for while that model's server loads it (#775). */
    loading: string | null;
    /** Whether that model's server just turned its call away for too many requests (#1066). */
    busy: boolean;
}
/** The most words a task's name and its summary hold: the activity views' own bounds. */
const TASK_NAME_WORDS = 8;
const TASK_SUMMARY_WORDS = 10;
/** `text`'s first line, to `most` words, with an ellipsis when it was cut. */
function firstWords(text: string, most: number): string {
    const words = text.trim().split('\n', 1).join('').split(/\s+/).filter(Boolean);
    return words.length > most ? `${words.slice(0, most).join(' ')}…` : words.join(' ');
}
/** The app's own calls to the local API: the owner's clicks, recorded, but not the agent's work. */
function ownApp(caller: string): boolean {
    return caller === 'ui' || caller.startsWith('ui,');
}
/** How the broker's working status names the message `text`: its first line, cut. */
const NAMED_CHARS = 80;
function named(text: string): string {
    const lines = text.trim().split('\n');
    const line = [...lines.slice(0, 1).join('').trimEnd()];
    return `${line.slice(0, NAMED_CHARS).join('')}${line.length > NAMED_CHARS || lines.length > 1 ? '…' : ''}`;
}
/** What a working task's run is doing. */
function stepWords(task: Task): string {
    return task.busy ? BUSY : task.loading !== null ? loadingWords(task.loading) : task.step === null ? WORKING : task.step === 'model' ? THINKING : DOING[task.step];
}
/** A task, while the agent is at work or, `isIdle`, on nothing: then one with no answer isn't waited for either. What it does of one isn't known while the app hears nothing of it, `isUnheard`. */
function projectTask(task: Task, { doing, isWaiting }: Asked, isUnheard: boolean): ActivityThread {
    const isIdle = doing === null;
    const isUnsettled = task.answer === null && (task.isOver || isIdle);
    const done = task.answer !== null || isUnsettled;
    const open = !isUnsettled ? isUnheard ? UNHEARD : isWaiting ? { title: 'Waiting its turn', summary: 'It starts once the agent has finished in another chat.' } : { title: stepWords(task), summary: 'The agent is working on it.' } : task.isOver ? { title: 'Over', summary: 'It’s over. The chat says what came of it.' } : { title: 'Not answered', summary: 'The agent isn’t working on it.' };
    const said = task.answer === null ? '' : firstWords(task.answer, TASK_SUMMARY_WORDS);
    // A short answer is still said in a few words of Hatchling's own.
    const summary = task.answer === null ? open.summary : said.split(' ').length < 4 ? `The agent answered: ${said}` : said;
    const laneId = `${task.id}:agent`;
    const rows: ActivityRow[] = task.answer === null ? [] : [{ id: `${task.id}:answer`, workId: task.id, laneId, title: 'Answered', subtitle: summary, icon: 'check', report: `The agent answered:\n\n${quoted(task.answer)}`, startedAt: task.startedAt, endedAt: task.lastAt, durationMs: between(task.startedAt, task.lastAt), outputFailed: false, status: 'success', phase: 'action' }];
    return {
        id: task.id,
        chatId: task.chatId,
        name: firstWords(task.ask, TASK_NAME_WORDS),
        subtitle: summary,
        statusTitle: task.answer === null ? open.title : 'Answered',
        // Nothing says that it was completed: the app shows its title then.
        // One nothing is heard of isn't said to be going on either.
        state: isUnsettled || (!done && isUnheard) ? 'interrupted' : done ? 'completed' : 'running',
        verdict: null,
        summary,
        finishMessage: summary,
        time: clockTime(task.lastAt),
        startedAt: task.startedAt,
        endedAt: done ? task.lastAt : null,
        evidenceArtifactId: null,
        lanes: [{ id: laneId, name: 'Main agent', parentId: null, rows }],
        pendingSteps: [],
    };
}
/** The harnesses Hatchling knows, by their skill names. */
const HARNESS_NAMES: Readonly<Partial<Record<string, string>>> = { 'claude-code': 'Claude Code', 'codex-cli': 'Codex CLI' };
/** How each harness run ended, in the user's words. */
const HARNESS_OUTCOMES: Readonly<Record<HarnessOutcome, {
    readonly status: Verdict;
    readonly icon: ActionIcon;
    readonly title: string;
    readonly said: string;
}>> = {
    done: { status: 'success', icon: 'check', title: 'Finished its task', said: 'finished its task' },
    needs_clarification: { status: 'partial', icon: 'warning', title: 'Asked a question', said: 'stopped to ask a question, which the next brief answers' },
    failed: { status: 'failed', icon: 'warning', title: 'Did not finish', said: 'did not finish' },
    timed_out: { status: 'failed', icon: 'clock', title: 'Ran out of time', said: 'ran out of time and was stopped' },
    refused: { status: 'failed', icon: 'warning', title: 'Refused before it started', said: 'was refused by Hatchling before it started' },
};
/** How each file sent into the agent's inbox ended, in the user's words. */
const GIVEN_ENDINGS: Readonly<Record<FileOutEnded, {
    readonly status: Verdict;
    readonly icon: ActionIcon;
    readonly title: string;
    readonly said: string;
}>> = {
    offered: { status: 'success', icon: 'file', title: 'Gave you a file', said: 'Hatchling keeps it for you in its Library.' },
    withheld: { status: 'failed', icon: 'warning', title: 'A file was withheld', said: 'It held a secret Hatchling keeps, and wasn’t given. Giving files was turned off for that conversation.' },
    unchecked: { status: 'interrupted', icon: 'warning', title: 'A file couldn’t be checked', said: 'It couldn’t be checked for the secrets Hatchling keeps, so it wasn’t given, and nothing was turned off.' },
    refused: { status: 'failed', icon: 'warning', title: 'A file wasn’t given', said: 'Hatchling didn’t give it, and told the agent why.' },
};
/** A folder the agent gave the owner, kept. */
const GIVEN_FOLDER = { status: 'success', icon: 'file', title: 'Gave you a folder', said: 'Hatchling keeps it for you in its Library.' } as const;
interface FileEnding {
    readonly status: Verdict;
    readonly icon: ActionIcon;
    readonly title: string;
    readonly said: string;
}
const FILE_ENDINGS: Readonly<Record<FileInEnded, FileEnding>> = {
    placed: { status: 'success', icon: 'file', title: 'Put a file in the agent’s inbox', said: 'The agent can read it there, and can change none of it.' },
    refused: { status: 'failed', icon: 'warning', title: 'A file wasn’t put in the agent’s inbox', said: 'It wasn’t taken, and nothing was put. Hatchling said why when it was sent.' },
    unknown: { status: 'interrupted', icon: 'warning', title: 'Not known whether a file was put', said: 'Hatchling sent it, but didn’t hear back. The inbox’s list says whether it is there.' },
    abandoned: { status: 'interrupted', icon: 'warning', title: 'A file was let go before it was whole', said: 'It stopped part way: a part came out of order, its connection closed, or it waited too long. Nothing was put.' },
};
/** How a file that waited for the owner's yes ended (#1525), by whose word. */
const ANSWERED: Readonly<Record<FileAnswer, FileEnding>> = {
    yes: { status: 'success', icon: 'file', title: 'A file was given, by your yes', said: 'It waited for you outside the agent’s inbox. The agent can read it there now, and can change none of it.' },
    no: { status: 'success', icon: 'file', title: 'A file wasn’t given, by your no', said: 'It wasn’t put in the agent’s inbox, and Hatchling’s copy is deleted.' },
    nobody: { status: 'interrupted', icon: 'warning', title: 'A file wasn’t given: nobody answered', said: 'It waited for your yes for at least seven days. It wasn’t put in the agent’s inbox, and Hatchling’s copy is deleted.' },
};
const YES_UNKNOWN: FileEnding = { status: 'interrupted', icon: 'warning', title: 'Not known whether a file was given', said: 'You said yes, and Hatchling didn’t hear whether the inbox took it. It isn’t put there a second time. The inbox’s list says whether it is there.' };
function endingOf({ ended, answered }: Crossing): FileEnding {
    if (answered === null)
        return FILE_ENDINGS[ended];
    return answered === 'yes' && ended !== 'placed' ? YES_UNKNOWN : ANSWERED[answered];
}
/** What each kind of API request did, in the user's words. */
const REQUESTS: Readonly<Record<ApiRequest, string>> = {
    hello: 'Connected',
    subscribe: 'Followed the activity',
    send_message: 'Sent a message',
    new_conversation: 'Started a new conversation',
    stop_run: 'Stopped the agent',
    list_schedule_runs: 'Read which schedules are working now',
    stop_schedule_run: 'Stopped a schedule’s run',
    list_schedule_notes: 'Read where schedules’ runs got to',
    clear_schedule_note: 'Cleared where a schedule’s run got to',
    keep_going: 'Asked the agent to keep going',
    decide: 'Answered a request',
    manage_grants: 'Managed the standing grants',
    manage_schedule: 'Changed a schedule',
    invoke_skill: 'Ran a skill',
    open_artifact: 'Opened a file',
    share_artifact: 'Shared a file',
    attach_artifact: 'Attached a file',
    save_file: 'Saved a file',
    take_control: 'Took over the browser',
    return_control: 'Handed back the browser',
    stop_browser: 'Stopped the browser',
    browser_input: 'Acted on the browser page',
    keep_signed_in: 'Kept a sign-in for the agent',
    manage_profiles: 'Managed the sites kept signed in',
    manage_sign_ins: 'Managed the sign-ins Hatchling fills',
    read_usage: 'Read the model usage',
    set_usage_limits: 'Set the usage limits',
    read_model: 'Read the model',
    read_setup: 'Read what’s set up',
    pause: 'Paused Hatchling',
    resume: 'Resumed Hatchling',
    set_away: 'Set when Hatchling pauses while you’re away',
    set_model: 'Chose the model',
    set_model_reasoning: 'Chose how hard the model thinks',
    switch_model_server: 'Switched the model server',
    read_feed: 'Read the Feed page',
    manage_suggestions: 'Managed the Ideas page',
    manage_review: 'Managed the Review page',
    manage_runs: 'Read what a run’s model saw',
    manage_chats: 'Managed your chats',
    manage_goals: 'Managed your goals',
    manage_memory: 'Managed your memory',
    manage_said: 'Managed the messages you wrote',
    manage_skills: 'Managed your skills',
    list_decisions: 'Read the approvals history',
    list_covered: 'Read what your standing grants allowed',
    give_code: 'Gave a one-time code for the browser',
    decline_code: 'Declined to give a one-time code',
    begin_file_in: 'Began sending a file to the agent',
    file_in_part: 'Sent part of a file to the agent',
    end_file_in: 'Finished sending a file to the agent',
    answer_file: 'Answered whether the agent gets a file',
    list_inbox: 'Listed the agent’s inbox',
    list_waiting: 'Listed the files that wait for your yes',
    remove_inbox_file: 'Removed a file from the agent’s inbox',
    list_library: 'Listed the Library',
    begin_file_out: 'Began downloading from the Library',
    file_out_part: 'Downloaded part of a download from the Library',
    remove_library_file: 'Removed an item from the Library',
    list_folder: 'Read a folder’s list in the Library',
    start_call: 'Started a call',
    call_sound: 'Sent the sound of a call',
    stop_speaking: 'Stopped an answer being read out',
    end_call: 'Ended a call',
};
const FAILURES: Readonly<Record<ChildFailure, string>> = {
    timeout: 'Ran out of time',
    cell_failed: 'Its sandbox stopped working',
    budget_exhausted: 'Used up its step budget',
};
const FINISHES: Readonly<Record<ChildVerdict, Pick<Ending, 'status' | 'icon' | 'title'> & {
    readonly what: string;
}>> = {
    ok: { status: 'success', icon: 'check', title: 'Finished its task', what: 'Completed its brief' },
    partial: { status: 'partial', icon: 'warning', title: 'Finished part of its task', what: 'Completed part of its brief' },
};
function steps(value: number): string {
    return count(value, 'step', 'steps');
}
/** The events that end a subagent. */
type Terminal = Extract<ActivityEvent, {
    readonly event: 'subagent_finished' | 'subagent_killed' | 'subagent_failed';
}>;
/** How one subagent ended, in the user's words. */
function ending(event: Terminal, ordinal: number): Ending {
    const name = `Subagent ${ordinal}`;
    switch (event.event) {
        case 'subagent_finished': {
            const finish = FINISHES[event.verdict];
            return { status: finish.status, icon: finish.icon, at: event.ts, title: finish.title, subtitle: `${finish.what} in ${steps(event.steps_spent)}`, report: `${name} returned: ${finish.what.toLowerCase()}, in ${steps(event.steps_spent)}. The broker keeps a hash of its result next to the hash of its brief.` };
        }
        case 'subagent_killed': {
            const kept = typeof event.partial_result_hash === 'string' ? 'What it had produced before it stopped was kept.' : 'It had produced nothing when it stopped.';
            return { status: 'interrupted', icon: 'run', at: event.ts, title: 'Stopped by the main agent', subtitle: `Stopped after ${steps(event.steps_spent)}`, report: `The main agent stopped ${name} after ${steps(event.steps_spent)}. Being stopped is not a failure of the subagent. ${kept}\n\nThe main agent's reason:\n\n${quoted(event.reason)}` };
        }
        case 'subagent_failed': {
            const what = FAILURES[event.failure];
            const detail = event.detail.trim() === '' ? '' : `\n\nWhat it reported:\n\n${quoted(event.detail)}`;
            return { status: 'failed', icon: 'warning', at: event.ts, title: what, subtitle: `Failed after ${steps(event.steps_spent)}`, report: `${name} failed on its own: ${what.toLowerCase()}. The main agent carries on, with this failure as the subagent's result.${detail}` };
        }
    }
}
function dispatchRow(run: Run, child: Child, spawn: Spawn): ActivityRow {
    const budget = `a budget of ${steps(spawn.budget)}`;
    const grants = count(spawn.grants, 'narrowed capability', 'narrowed capabilities');
    return { id: `${child.id}:dispatch`, workId: child.id, laneId: run.id, title: `Started subagent ${child.ordinal}`, subtitle: `Gave it ${budget} and ${grants}`, icon: 'run', report: `The main agent started subagent ${child.ordinal} with ${budget} and ${grants}. The steps are spent when they are given. The broker keeps a hash of the subagent's exact brief.`, startedAt: spawn.at, endedAt: spawn.at, durationMs: null, outputFailed: false, status: 'success', phase: 'dispatch' };
}
function finishRow(child: Child, end: Ending): ActivityRow {
    return { id: `${child.id}:finish`, workId: child.id, laneId: child.id, title: end.title, subtitle: end.subtitle, icon: end.icon, report: end.report, startedAt: child.spawn?.at ?? null, endedAt: end.at, durationMs: between(child.spawn?.at ?? null, end.at), outputFailed: end.status === 'failed', status: end.status, phase: 'finish' };
}
function workingStep(child: Child): RunningActivityStep {
    const spent = child.spawn === null ? `${steps(child.stepsSpent)} used` : `${child.stepsSpent} of ${steps(child.spawn.budget)} used`;
    const report = child.note === null ? 'No progress has been reported yet.' : `The latest progress it reported:\n\n${quoted(child.note)}`;
    return { id: `${child.id}:working`, workId: child.id, laneId: child.id, title: 'Working on its task', subtitle: spent, report, startedAt: child.spawn?.at ?? null };
}
function tally(children: readonly Child[]): string {
    const ended = (status: Verdict): number => children.filter(child => child.ending?.status === status).length;
    const parts = [[ended('success'), 'finished'], [ended('partial'), 'finished part of their task'], [ended('interrupted'), 'were stopped'], [ended('failed'), 'failed']] as const;
    const said = parts.filter(([value]) => value > 0).map(([value, what]) => `${value} ${what}`);
    return `Of ${count(children.length, 'subagent', 'subagents')}: ${said.join(', ')}. The run's own outcome is not part of the activity record yet.`;
}
function project(run: Run, isUnheard: boolean): ActivityThread {
    const children = [...run.children.values()];
    const working = children.filter(child => child.ending === null);
    const lanes: ActivityLane[] = [
        { id: run.id, name: 'Main agent', parentId: null, rows: children.flatMap(child => child.spawn === null ? [] : [dispatchRow(run, child, child.spawn)]) },
        ...children.map(child => ({ id: child.id, name: `Subagent ${child.ordinal}`, parentId: run.id, rows: child.ending === null ? [] : [finishRow(child, child.ending)] })),
    ];
    const running = working.length > 0;
    const unheard = running && isUnheard;
    const summary = unheard ? UNHEARD.summary : running ? `${count(working.length, 'subagent is', 'subagents are')} still working.` : tally(children);
    return {
        id: run.id,
        name: 'Delegated work',
        subtitle: `${count(children.length, 'subagent', 'subagents')} started · ${unheard ? 'not known now' : running ? `${working.length} still working` : 'all have ended'}`,
        statusTitle: unheard ? UNHEARD.title : running ? 'Subagents working' : 'Subagents ended',
        state: unheard ? 'interrupted' : running ? 'running' : 'completed',
        verdict: null,
        summary,
        finishMessage: summary,
        time: clockTime(run.lastAt),
        startedAt: run.startedAt,
        endedAt: null,
        evidenceArtifactId: null,
        lanes,
        pendingSteps: unheard ? [] : working.map(workingStep),
    };
}
function callRow(laneId: string, caller: string, call: Call): ActivityRow {
    const what = REQUESTS[call.request];
    const held = count(call.grants, 'capability', 'capabilities');
    const outcome = call.served ? `The API served it, with the caller's ${held}.` : `The API refused it before any part of Hatchling acted on it. The caller held ${held}.`;
    return { id: call.id, workId: call.id, laneId, title: what, subtitle: call.served ? `Served, with ${held}` : `Refused, with ${held}`, icon: call.served ? 'check' : 'warning', report: `${caller}: ${what.toLowerCase()}. ${outcome}`, startedAt: call.at, endedAt: call.at, durationMs: null, outputFailed: !call.served, status: call.served ? 'success' : 'failed', phase: 'action' };
}
function projectCalls(calls: Calls): ActivityThread {
    const callers = [...calls.callers.values()];
    const all = callers.flatMap(caller => caller.calls);
    const refused = all.filter(call => !call.served).length;
    const lanes: ActivityLane[] = callers.map((caller, index) => {
        const laneId = `${calls.id}:${index}`;
        return { id: laneId, name: caller.name, parentId: null, rows: caller.calls.map(call => callRow(laneId, caller.name, call)) };
    });
    const summary = `${count(all.length, 'call', 'calls')} from ${count(callers.length, 'caller', 'callers')}: ${all.length - refused} served, ${refused} refused.`;
    return {
        id: calls.id,
        name: 'Local API calls',
        subtitle: `${count(all.length, 'call', 'calls')} · ${all.length - refused} served, ${refused} refused`,
        statusTitle: 'API calls recorded',
        state: 'completed',
        verdict: null,
        summary,
        finishMessage: summary,
        time: clockTime(calls.lastAt),
        startedAt: calls.startedAt,
        endedAt: null,
        evidenceArtifactId: null,
        lanes,
        pendingSteps: [],
    };
}
function harnessRow(laneId: string, label: string, run: HarnessRun): ActivityRow {
    const end = HARNESS_OUTCOMES[run.outcome];
    const files = count(run.files, 'file', 'files');
    return { id: run.id, workId: run.id, laneId, title: end.title, subtitle: `Changed ${files}`, icon: end.icon, report: `${label} ${end.said}, changing ${files}. Hatchling pinned the exact program that ran, and keeps a hash of the brief it was given. Any changes are a patch for review, not applied.`, startedAt: run.at, endedAt: run.at, durationMs: null, outputFailed: end.status === 'failed', status: end.status, phase: 'action' };
}
function projectHarness(harnessed: Harnessed): ActivityThread {
    const harnesses = [...harnessed.harnesses.values()];
    const runs = harnesses.flatMap(harness => harness.runs);
    const done = runs.filter(run => run.outcome === 'done').length;
    const lanes: ActivityLane[] = harnesses.map((harness, index) => {
        const laneId = `${harnessed.id}:${index}`;
        const label = HARNESS_NAMES[harness.name] ?? harness.name;
        return { id: laneId, name: label, parentId: null, rows: harness.runs.map(run => harnessRow(laneId, label, run)) };
    });
    const summary = `${count(runs.length, 'run', 'runs')} of ${count(harnesses.length, 'harness', 'harnesses')}: ${done} finished, ${runs.length - done} did not.`;
    return {
        id: harnessed.id,
        name: 'Coding harness runs',
        subtitle: `${count(runs.length, 'run', 'runs')} · ${done} finished, ${runs.length - done} did not`,
        statusTitle: 'Harness runs recorded',
        state: 'completed',
        verdict: null,
        summary,
        finishMessage: summary,
        time: clockTime(harnessed.lastAt),
        startedAt: harnessed.startedAt,
        endedAt: null,
        evidenceArtifactId: null,
        lanes,
        pendingSteps: [],
    };
}
/** A file's size, in the user's words. */
function size(bytes: number): string {
    if (bytes < 1024)
        return count(bytes, 'byte', 'bytes');
    if (bytes < 1048576)
        return `${Number((bytes / 1024).toFixed(1))} KB`;
    return `${Number((bytes / 1048576).toFixed(1))} MB`;
}
function crossingRow(laneId: string, crossing: Crossing): ActivityRow {
    const end = endingOf(crossing);
    const named = crossing.name === null ? `A file of ${size(crossing.bytes)}` : `${crossing.name}, ${size(crossing.bytes)}`;
    const where = crossing.name === null ? '' : ` The agent reads it at /workspace/inbox/${crossing.name}.`;
    return { id: crossing.id, workId: crossing.id, laneId, title: end.title, subtitle: named, icon: end.icon, report: `${named}. ${end.said}${where}`, startedAt: crossing.at, endedAt: crossing.at, durationMs: null, outputFailed: end.status === 'failed', status: end.status, phase: 'action' };
}
function givenRow(laneId: string, given: Given): ActivityRow {
    // A folder kept says so, with its count of files.
    const files = given.ended === 'offered' ? given.files : null;
    const end = files === null ? GIVEN_ENDINGS[given.ended] : GIVEN_FOLDER;
    const held = files === null ? size(given.bytes) : `${count(files, 'file', 'files')}, ${size(given.bytes)}`;
    // A name is shown only when it is one the broker gives.
    const named = given.name === null || !isLibraryName(given.name) ? `${files === null ? 'A file' : 'A folder'} of ${held}` : `${given.name}, ${held}`;
    return { id: given.id, workId: given.id, laneId, title: end.title, subtitle: named, icon: end.icon, report: `${named}. ${end.said}`, startedAt: given.at, endedAt: given.at, durationMs: null, outputFailed: end.status === 'failed', status: end.status, phase: 'action' };
}
/** The thread of what the run `runId` gave the owner, or couldn't. */
export function givenThread(runId: string): string {
    return `${runId}:given`;
}
/** The thread of the answer that the event `eventId` says was cut short. */
export function stoppedThread(eventId: string): string {
    return `${eventId}:stopped`;
}
function projectHanded(handed: Handed): ActivityThread {
    const all = handed.given;
    const offered = all.filter(given => given.ended === 'offered').length;
    const laneId = givenThread(handed.id);
    const summary = `${count(all.length, 'file', 'files')} from the agent: ${offered} given to you, ${all.length - offered} not.`;
    return {
        id: laneId,
        name: 'Files from the agent',
        subtitle: `${count(all.length, 'file', 'files')} · ${offered} given to you`,
        statusTitle: 'Files recorded',
        state: 'completed',
        verdict: null,
        summary,
        finishMessage: summary,
        time: clockTime(handed.lastAt),
        startedAt: handed.startedAt,
        endedAt: null,
        evidenceArtifactId: null,
        lanes: [{ id: laneId, name: 'To you, from the agent’s computer', parentId: null, rows: all.map(given => givenRow(laneId, given)) }],
        pendingSteps: [],
    };
}
function projectStopped(stopped: Stopped): ActivityThread {
    const laneId = stoppedThread(stopped.id);
    const lost = stopped.lost === 0 ? 'No command was running in its computer.' : `It lost ${count(stopped.lost, 'command', 'commands')} in its computer.`;
    const summary = `Hatchling stopped before it answered you. ${lost} Nothing was run again.`;
    const subtitle = stopped.lost === 0 ? 'No command was running then' : `${count(stopped.lost, 'command', 'commands')} lost when it stopped`;
    const row: ActivityRow = { id: stopped.id, workId: stopped.id, laneId, title: 'Stopped before it answered', subtitle, icon: 'warning', report: summary, startedAt: stopped.startedAt, endedAt: stopped.startedAt, durationMs: null, outputFailed: false, status: 'interrupted', phase: 'action' };
    return {
        id: laneId,
        name: 'An answer Hatchling stopped',
        subtitle,
        statusTitle: 'Interrupted',
        state: 'interrupted',
        verdict: 'interrupted',
        summary,
        finishMessage: summary,
        time: clockTime(stopped.lastAt),
        startedAt: stopped.startedAt,
        endedAt: stopped.startedAt,
        evidenceArtifactId: null,
        lanes: [{ id: laneId, name: 'When Hatchling came back', parentId: null, rows: [row] }],
        pendingSteps: [],
    };
}
/** The most words of a schedule's name in the name of its stopped run: with the others there, a thread's own bound. */
const HALTED_WORDS = 6;
function projectHalted(halted: Halted, scheduled: (id: string) => string | undefined): ActivityThread {
    const laneId = `${halted.id}:halted`;
    const task = firstWords(scheduled(halted.schedule) ?? '', HALTED_WORDS);
    const [name, title, lane] = halted.isRemoved
        ? ['A run of a schedule that was removed', 'It was stopped', 'The removal']
        : [task === '' ? 'A schedule’s run you stopped' : `You stopped “${task}”`, 'You stopped it', 'Your Stop'];
    const summary = halted.isRemoved
        ? 'Its schedule was removed while this run went on, so it was stopped. Nothing it said after that was delivered.'
        : 'You stopped this run of a schedule. Nothing it said after that was delivered, and it isn’t tried again. A schedule that repeats runs at its next time.';
    const row: ActivityRow = { id: halted.id, workId: halted.id, laneId, title, subtitle: 'Nothing more of it was delivered', icon: 'warning', report: summary, startedAt: halted.startedAt, endedAt: halted.startedAt, durationMs: null, outputFailed: false, status: 'interrupted', phase: 'action' };
    return {
        id: laneId,
        name,
        subtitle: 'Nothing more of it was delivered',
        statusTitle: title,
        state: 'interrupted',
        verdict: 'interrupted',
        summary,
        finishMessage: summary,
        time: clockTime(halted.lastAt),
        startedAt: halted.startedAt,
        endedAt: halted.startedAt,
        evidenceArtifactId: null,
        lanes: [{ id: laneId, name: lane, parentId: null, rows: [row] }],
        pendingSteps: [],
    };
}
/** A call's length in words: `45 seconds`, `12 minutes`. */
function callLength(seconds: number): string {
    return seconds < 60 ? count(seconds, 'second', 'seconds') : count(Math.round(seconds / 60), 'minute', 'minutes');
}
function projectCalled(called: Called): ActivityThread {
    const laneId = `${called.id}:called`;
    const subtitle = `It lasted ${callLength(called.seconds)}`;
    const summary = `You had a call with the agent. ${subtitle}. What was said in it is in your chat; its sound was never kept.`;
    const row: ActivityRow = { id: called.id, workId: called.id, laneId, title: 'The call ended', subtitle, icon: 'check', report: summary, startedAt: called.startedAt, endedAt: called.startedAt, durationMs: null, outputFailed: false, status: 'success', phase: 'action' };
    return {
        id: laneId,
        name: 'A call with the agent',
        subtitle,
        statusTitle: 'Call ended',
        state: 'completed',
        verdict: null,
        summary,
        finishMessage: summary,
        time: clockTime(called.lastAt),
        startedAt: called.startedAt,
        endedAt: called.startedAt,
        evidenceArtifactId: null,
        lanes: [{ id: laneId, name: 'The call', parentId: null, rows: [row] }],
        pendingSteps: [],
    };
}
/** A script that never started, busy or not, is told as that. A wait for the computer that came to nothing is no failure, and no success. */
function projectScripted(script: Scripted): ActivityThread {
    const laneId = `${script.id}:script`;
    const { end, printed } = script.ran;
    const failed = hasFailed(end);
    const ran = hasRun(end);
    const status = failed ? 'failed' : ran ? 'success' : 'interrupted';
    const subtitle = endWords(script.ran);
    const summary = ran
        ? `Hatchling ran a script you approved for a schedule, by itself and with no AI. ${subtitle}.${printed === 0 ? '' : ' What it printed is in your chat.'} The copy that ran has the SHA-256 ${script.sha256}.`
        : `A script you approved for a schedule was due. ${subtitle}. The copy you approved has the SHA-256 ${script.sha256}.`;
    const row: ActivityRow = { id: script.id, workId: script.id, laneId, title: ran ? 'The script’s run was over' : 'The script didn’t run', subtitle, icon: status === 'success' ? 'check' : 'warning', report: summary, startedAt: script.startedAt, endedAt: script.startedAt, durationMs: script.ran.ran_ms, outputFailed: failed, status, phase: 'action' };
    return {
        id: laneId,
        name: 'A script on a schedule',
        subtitle,
        statusTitle: !ran ? 'Script didn’t run' : failed ? 'Script failed' : 'Script ran',
        state: status === 'success' ? 'completed' : status,
        verdict: null,
        summary,
        finishMessage: summary,
        time: clockTime(script.lastAt),
        startedAt: script.startedAt,
        endedAt: script.startedAt,
        evidenceArtifactId: null,
        lanes: [{ id: laneId, name: 'The script', parentId: null, rows: [row] }],
        pendingSteps: [],
    };
}
function projectCrossings(crossings: Crossings): ActivityThread {
    const all = crossings.crossings;
    const placed = all.filter(crossing => crossing.ended === 'placed').length;
    const laneId = `${crossings.id}:files`;
    const summary = `${count(all.length, 'file', 'files')} sent to the agent: ${placed} put in its inbox, ${all.length - placed} not.`;
    return {
        id: `${crossings.id}:files`,
        name: 'Files for the agent',
        subtitle: `${count(all.length, 'file', 'files')} · ${placed} put in its inbox`,
        statusTitle: 'Files recorded',
        state: 'completed',
        verdict: null,
        summary,
        finishMessage: summary,
        time: clockTime(crossings.lastAt),
        startedAt: crossings.startedAt,
        endedAt: null,
        evidenceArtifactId: null,
        lanes: [{ id: laneId, name: 'Into the agent’s inbox', parentId: null, rows: all.map(crossing => crossingRow(laneId, crossing)) }],
        pendingSteps: [],
    };
}
/** One thread, whichever kind it is. */
function projectAny(thread: Run | Calls | Harnessed | Crossings | Handed | Stopped | Halted | Called | Scripted | Trail, isUnheard: boolean, called: (chatId: string) => string, scheduled: (id: string) => string | undefined): ActivityThread {
    switch (thread.kind) {
        case 'trail':
            return projectTrail(thread, called);
        case 'run':
            return project(thread, isUnheard);
        case 'calls':
            return projectCalls(thread);
        case 'harness':
            return projectHarness(thread);
        case 'files':
            return projectCrossings(thread);
        case 'handed':
            return projectHanded(thread);
        case 'stopped':
            return projectStopped(thread);
        case 'halted':
            return projectHalted(thread, scheduled);
        case 'called':
            return projectCalled(thread);
        case 'script':
            return projectScripted(thread);
    }
}
/** What was asked in one chat, and what the agent does of it. */
interface Asked {
    /** What the agent works on there, as the broker names the message; none while it works on nothing, and not known until the broker says. */
    doing: string | null | undefined;
    /** What was asked waits for another chat's run to end. */
    isWaiting: boolean;
    /** The task it was done with last, with no answer known: its answer may still come. */
    left: Task | undefined;
    /** The tasks the agent isn't done with, oldest first: it takes them in turn. */
    readonly waiting: Task[];
}
/** The activity threads, built from activity events in sequence order. */
export class ActivityBook {
    readonly #runs = new Map<string, Run>();
    readonly #calls = new Map<string, Calls>();
    readonly #crossings = new Map<string, Crossings>();
    readonly #handed = new Map<string, Handed>();
    readonly #stopped = new Map<string, Stopped>();
    readonly #halted = new Map<string, Halted>();
    readonly #called = new Map<string, Called>();
    readonly #scripts = new Map<string, Scripted>();
    readonly #harnessed = new Map<string, Harnessed>();
    readonly #tasks = new Map<string, Task>();
    readonly #trails = new Map<string, Trail>();
    /** What was asked in each chat, by the app's chat id. */
    readonly #asked = new Map<string, Asked>();
    /** Whether each run answered the owner, by its cell, as its summary says: any other is background work. */
    readonly #answers = new Map<string, boolean>();
    /** The replies whose run hasn't said yet what it was, by its cell, each with the task it's the answer to if it was the owner's. */
    readonly #unsorted = new Map<string, {
        readonly asked: Task;
        readonly text: string;
        readonly ts: string;
    }>();
    /** The tasks another's run took into it: its answer is theirs, and they are no threads of their own. */
    readonly #joined = new Set<Task>();
    /** Every thread, in the order each first appeared. */
    #order: (Run | Calls | Harnessed | Crossings | Handed | Stopped | Halted | Called | Scripted | Task | Trail)[] = [];
    /** The cell of the run whose trail is the thread `threadId`; none for any other thread (WO-060). */
    cellOf(threadId: string): string | undefined {
        return this.#trails.get(threadId)?.cell;
    }
    #in(chatId: string): Asked {
        const asked = this.#asked.get(chatId) ?? { doing: undefined, isWaiting: false, left: undefined, waiting: [] };
        this.#asked.set(chatId, asked);
        return asked;
    }
    /** The chat `chatId` is gone, and what was asked in it goes from here: it's in the owner's words. What its runs did stays, as in the broker's log. */
    forget(chatId: string): void {
        this.#asked.delete(chatId);
        for (const task of this.#tasks.values())
            if (task.chatId === chatId)
                this.#tasks.delete(task.id);
        this.#order = this.#order.filter(thread => thread.kind !== 'task' || thread.chatId !== chatId);
        for (const [run, { asked }] of this.#unsorted)
            if (asked.chatId === chatId)
                this.#unsorted.delete(run);
    }
    /**
     * Apply one event. A subagent's first ending is its ending: a later,
     * contradictory one is ignored. Events for a subagent whose spawn was not
     * retained still land in its lane, without the facts the spawn carried.
     */
    apply(event: ActivityEvent): void {
        if (event.event === 'run_summary') {
            this.#answers.set(event.cell_id, event.chat);
            const reply = this.#unsorted.get(event.cell_id);
            this.#unsorted.delete(event.cell_id);
            if (event.chat && reply !== undefined)
                this.#answer(reply.asked, reply.text, reply.ts);
            // A run's summary is written once, when its session ends: one seen
            // again in a replay changes nothing.
            if (!this.#trails.has(event.event_id))
                this.#begin<Trail>(this.#trails, { kind: 'trail', id: event.event_id, startedAt: event.ts, lastAt: event.ts, chat: event.chat, chatId: appChat(event.chat_id ?? MAIN_CHAT), cell: event.cell_id, tools: event.tools, given: event.said ?? 0, from: (event.looked_in ?? []).map(appChat), refusals: event.refusals ?? [], modelCalls: event.model_calls, modelCallsRefused: event.model_calls_refused, peakInputTokens: event.peak_input_tokens, outputTokens: event.output_tokens });
            return;
        }
        if (event.event === 'harness_run') {
            const harnessed = this.#harnessed.get(event.run_id) ?? this.#begin<Harnessed>(this.#harnessed, { kind: 'harness', id: event.run_id, startedAt: event.ts, lastAt: event.ts, harnesses: new Map<string, Harness>() });
            harnessed.lastAt = event.ts;
            const harness = harnessed.harnesses.get(event.harness) ?? { name: event.harness, runs: [] };
            harnessed.harnesses.set(event.harness, harness);
            harness.runs.push({ id: event.event_id, at: event.ts, outcome: event.outcome, files: event.files_changed });
            return;
        }
        if (event.event === 'file_in') {
            const crossings = this.#crossings.get(event.run_id) ?? this.#begin<Crossings>(this.#crossings, { kind: 'files', id: event.run_id, startedAt: event.ts, lastAt: event.ts, crossings: [] });
            if (crossings.crossings.some(crossing => crossing.id === event.event_id))
                return;
            crossings.lastAt = event.ts;
            crossings.crossings.push({ id: event.event_id, at: event.ts, name: event.name ?? null, bytes: event.bytes, ended: event.ended, answered: event.answered ?? null });
            return;
        }
        if (event.event === 'file_out') {
            const handed = this.#handed.get(event.run_id) ?? this.#begin<Handed>(this.#handed, { kind: 'handed', id: event.run_id, startedAt: event.ts, lastAt: event.ts, given: [] });
            if (handed.given.some(given => given.id === event.event_id))
                return;
            handed.lastAt = event.ts;
            handed.given.push({ id: event.event_id, at: event.ts, name: event.name ?? null, bytes: event.bytes, ended: event.ended, files: event.files ?? null });
            return;
        }
        if (event.event === 'run_interrupted') {
            // Written once, as Hatchling came back: one seen again in a replay
            // changes nothing.
            if (!this.#stopped.has(event.event_id))
                this.#begin<Stopped>(this.#stopped, { kind: 'stopped', id: event.event_id, startedAt: event.ts, lastAt: event.ts, lost: event.lost });
            return;
        }
        if (event.event === 'run_stopped') {
            // Written once, as it was stopped.
            if (!this.#halted.has(event.event_id))
                this.#begin<Halted>(this.#halted, { kind: 'halted', id: event.event_id, schedule: event.schedule_id, isRemoved: event.removed === true, startedAt: event.ts, lastAt: event.ts });
            return;
        }
        if (event.event === 'script_ran') {
            // Written once, as it was over: one seen again in a replay
            // changes nothing.
            if (!this.#scripts.has(event.event_id))
                this.#begin<Scripted>(this.#scripts, { kind: 'script', id: event.event_id, startedAt: event.ts, lastAt: event.ts, sha256: event.sha256, ran: event.ran });
            return;
        }
        if (event.event === 'called') {
            // Written once, as it ended: one seen again in a replay changes
            // nothing.
            if (!this.#called.has(event.event_id))
                this.#begin<Called>(this.#called, { kind: 'called', id: event.event_id, startedAt: event.ts, lastAt: event.ts, seconds: event.seconds });
            return;
        }
        if (event.event === 'api_call') {
            if (ownApp(event.caller))
                return;
            const calls = this.#calls.get(event.run_id) ?? this.#begin<Calls>(this.#calls, { kind: 'calls', id: event.run_id, startedAt: event.ts, lastAt: event.ts, callers: new Map<string, Caller>() });
            calls.lastAt = event.ts;
            const caller = calls.callers.get(event.caller) ?? { name: event.caller, calls: [] };
            calls.callers.set(event.caller, caller);
            caller.calls.push({ id: event.event_id, at: event.ts, request: event.request, served: event.outcome === 'served', grants: event.capabilities.length });
            return;
        }
        const run = this.#runs.get(event.run_id) ?? this.#begin<Run>(this.#runs, { kind: 'run', id: event.run_id, startedAt: event.ts, lastAt: event.ts, children: new Map<string, Child>() });
        run.lastAt = event.ts;
        const child = run.children.get(event.child_id) ?? { id: event.child_id, ordinal: run.children.size + 1, spawn: null, note: null, stepsSpent: 0, ending: null };
        run.children.set(child.id, child);
        if (event.event === 'subagent_spawned') {
            child.spawn = { at: event.ts, budget: event.budget_steps, grants: event.capabilities.length };
            return;
        }
        if (child.ending !== null)
            return;
        child.stepsSpent = event.steps_spent;
        if (event.event === 'subagent_progress') {
            child.note = event.note;
            return;
        }
        child.ending = ending(event, child.ordinal);
    }
    /**
     * Apply one chat message: the owner's starts a task in its chat, and
     * a reply answers one if a run that answered the owner wrote it. The
     * reply names its run, and that run's summary says which kind it was: it
     * may come a moment after the reply, which waits for it. A scheduled
     * run's reply is no task's answer. Hatchling's own notice names no run,
     * the one that a run failed or was stopped too, so it answers nothing: the
     * broker's status says when the agent is done. A reply that names no run
     * is an answer only while no run is at work. A message seen again in a
     * replay changes nothing.
     */
    chat(message: ChatMessage, ts: string): void {
        if (this.#tasks.has(message.message_id))
            return;
        const chatId = appChat(message.chat_id);
        const { doing, left, waiting: all } = this.#in(chatId);
        if (message.author === 'user') {
            all.push(this.#begin<Task>(this.#tasks, { kind: 'task', id: message.message_id, chatId, startedAt: ts, lastAt: ts, ask: message.text, answer: null, isOver: false, step: null, loading: null, busy: false }));
            this.#reach(chatId, ts, false);
            return;
        }
        // Shown again after a restart, an answer follows what it answers, and what came before that has none here.
        const waiting = all.at(doing === null ? -1 : 0);
        const run = message.run ?? null;
        const asked = waiting ?? (run === null ? undefined : left);
        if (asked === undefined || message.author !== 'agent')
            return;
        const isAnswer = run === null ? typeof doing !== 'string' : this.#answers.get(run);
        if (isAnswer === true)
            this.#answer(asked, message.text, ts);
        else if (isAnswer === undefined && run !== null)
            this.#unsorted.set(run, { asked, text: message.text, ts });
    }
    /** `text` is the answer to `asked`: the agent is done with it, and with any it had before it. */
    #answer(asked: Task, text: string, ts: string): void {
        if (asked.answer !== null)
            return;
        const { waiting } = this.#in(asked.chatId);
        this.#pass(asked.chatId, waiting.indexOf(asked), ts);
        if (waiting[0] === asked)
            waiting.shift();
        asked.isOver = false;
        asked.answer = text;
        asked.lastAt = ts;
    }
    /** The agent is done with the first `count` that wait in the chat, and what came of them isn't known here. */
    #pass(chatId: string, count: number, ts: string): void {
        const asked = this.#in(chatId);
        for (const task of asked.waiting.splice(0, Math.max(count, 0))) {
            task.isOver = true;
            task.lastAt = ts;
            asked.left = task;
        }
    }
    /** The agent works on the message the broker names: it's done with those before it. The last of several alike, `isNewest`, or the first. */
    #reach(chatId: string, ts: string, isNewest: boolean): void {
        const { doing, waiting } = this.#in(chatId);
        const isIt = ({ ask }: Task): boolean => named(ask) === doing;
        this.#pass(chatId, isNewest ? waiting.findLastIndex(isIt) : waiting.findIndex(isIt), ts);
    }
    /**
     * What the agent does now in a chat, as the broker said: works on the message
     * `detail` names, until the run that answers it is over, or nothing. It's
     * the last word on a task, however its run ended (#1414).
     */
    status(state: AgentState, detail: string, ts: string, wire: string | null = null, waitsFor: string | null = null): void {
        const chatId = appChat(wire ?? MAIN_CHAT);
        const asked = this.#in(chatId);
        const was = asked.doing;
        asked.isWaiting = waitsFor !== null;
        if (state === 'idle') {
            asked.doing = null;
            this.#pass(chatId, asked.waiting.length, ts);
        }
        else if (state === 'working') {
            asked.doing = detail;
            // What waited while it did nothing was left by an earlier stop.
            this.#reach(chatId, ts, was === null);
        }
    }
    /**
     * The run answering a chat's oldest waiting task took the owner's next `count`
     * messages into it: its answer is for them too, so they are no tasks of
     * their own. With none waiting behind it, nothing changes.
     */
    joined(count: number, ts: string, wire: string | null = null): void {
        const { waiting } = this.#in(appChat(wire ?? MAIN_CHAT));
        const [asked] = waiting;
        const taken = waiting.splice(1, count);
        if (asked === undefined || taken.length === 0)
            return;
        for (const task of taken)
            this.#joined.add(task);
        asked.lastAt = ts;
    }
    /**
     * The step the run answering a chat's waiting task just started: a tool, or
     * none while it waits for its model; with the model its server is
     * loading (#775), or whether it's busy (#1066), as the broker said.
     * With no task waiting it is nobody's, and changes nothing.
     */
    step(tool: ToolUse | null, ts: string, loading: string | null = null, busy = false, wire: string | null = null): void {
        const [asked] = this.#in(appChat(wire ?? MAIN_CHAT)).waiting;
        if (asked === undefined)
            return;
        asked.step = tool ?? 'model';
        asked.loading = loading;
        asked.busy = busy;
        asked.lastAt = ts;
    }
    /** Records a new thread under its id, in arrival order. */
    #begin<Thread extends Run | Calls | Harnessed | Crossings | Handed | Stopped | Halted | Called | Scripted | Task | Trail>(threads: Map<string, Thread>, thread: Thread): Thread {
        threads.set(thread.id, thread);
        this.#order.push(thread);
        return thread;
    }
    /** Fresh thread objects, newest first. What was asked in a chat that isn't there, as `hasChat` says, is in the owner's words, and isn't among them. What the agent does in one the app hears nothing of, as `isUnheard` says, isn't said; nor, of work that names no chat (null), while there's any such chat. A chat that's named is as it's `called` now, and a schedule as its task is, if it's `scheduled` and shown. */
    threads(hasChat: (chatId: string) => boolean, isUnheard: (chatId: string | null) => boolean, called: (chatId: string) => string, scheduled: (id: string) => string | undefined): ActivityThread[] {
        return this.#order.filter((thread) => thread.kind !== 'task' || (!this.#joined.has(thread) && hasChat(thread.chatId))).reverse().map(thread => thread.kind === 'task' ? projectTask(thread, this.#in(thread.chatId), isUnheard(thread.chatId)) : projectAny(thread, isUnheard(null), called, scheduled));
    }
}
