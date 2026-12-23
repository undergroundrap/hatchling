// "What the model saw" (WO-060): a run's model calls, turn by turn, in its
// evidence. Each turn says what it sent that was new, what the model thought
// (apart from its answer, and closed until asked), what it answered and what
// it asked to run. Read only when the owner asks: a trace can be long.
//
// Everything in a turn is the model's or its tools' words, shown as inert
// text in its own direction, every hidden character shown as its code point
// (STYLE_GUIDE §7). None of it becomes a control.
import type { AppContext } from '../../app/context.js';
import { h } from '../../components/dom.js';
import { loadingRegion } from '../../components/skeleton.js';
import { button } from '../../components/ui.js';
import type { ModelMessage, ModelTurn, RunsPort } from '../../session/runs.js';
import { revealedValue } from '../approvals/fields.js';
import { withCommands } from '../../components/commands.js';
const INTRO = 'Each call Hatchling made to the model for this run: what it sent that was new, what the model thought, and what it answered or asked to run. Read from the sealed trace Hatchling keeps, which only you can open.';
const NOT_KEPT = 'This call is noted without what it sent or answered: it was past the trace’s bounds.';
const EMPTY = 'The trace holds no calls to the model.';
/** Who a message is from, in the page's words. */
function from(role: string): string {
    switch (role) {
        case 'system': return 'The agent’s instructions';
        case 'user': return 'You';
        case 'tool': return 'A tool’s result';
        default: return role;
    }
}
/** How Hatchling's own word to the model starts: it goes in your role, some of it in one message with yours, one line ahead of it (`now_note` in hatchling-prompt, `memory_claims` in hatchling-agent). */
export const NOTE_STARTS: readonly string[] = ['This is from Hatchling, not the owner\'s words', 'This is Hatchling\'s own check, not the owner\'s words'];
/** A message's parts, each with who it's from: Hatchling's note apart from what you said after it. */
export function partsOf(sent: ModelMessage): readonly {
    readonly from: string;
    readonly text: string;
}[] {
    if (sent.role !== 'user' || !NOTE_STARTS.some(start => sent.text.startsWith(start)))
        return [{ from: from(sent.role), text: sent.text }];
    const line = sent.text.split('\n', 1)[0] ?? '';
    const rest = sent.text.slice(line.length).replace(/^\n+/, '');
    const note = { from: 'Hatchling’s note', text: line };
    return rest === '' ? [note] : [note, { from: from(sent.role), text: rest }];
}
/** Text as the model or a tool wrote it: whole, inert, its hidden characters shown. */
function said(text: string): HTMLElement {
    return h('pre', { class: 'model-saw-text' }, revealedValue(text));
}
/** A message sent: the instructions closed until asked, since they are long and the same every run. */
function message(sent: ModelMessage): HTMLElement[] {
    if (sent.role === 'system')
        return [h('details', { class: 'execution-details' }, h('summary', {}, `${from(sent.role)} (${sent.text.length.toLocaleString()} characters)`), said(sent.text))];
    return partsOf(sent).map(part => h('div', { class: 'model-saw-message' }, h('p', { class: 'model-saw-from' }, part.from), said(part.text)));
}
/** One turn, closed until asked. */
function turn(item: ModelTurn): HTMLElement {
    const body = h('div', { class: 'model-saw-turn' });
    if (!item.kept)
        body.append(h('p', { class: 'muted text-small' }, NOT_KEPT));
    if (item.unread)
        body.append(h('p', { class: 'muted text-small' }, item.unread));
    if (item.sent.length)
        body.append(h('h5', {}, 'Sent'), ...item.sent.flatMap(message));
    if (item.tools)
        body.append(h('p', { class: 'muted text-small' }, `It was offered ${item.tools} ${item.tools === 1 ? 'tool' : 'tools'}.`));
    if (item.thinking)
        body.append(h('details', { class: 'execution-details' }, h('summary', {}, 'What it thought'), said(item.thinking)));
    if (item.answer)
        body.append(h('h5', {}, 'It answered'), said(item.answer));
    if (item.toolCalls.length)
        body.append(h('h5', {}, 'It asked to run'), h('ul', { class: 'model-saw-calls' }, ...item.toolCalls.map(call => h('li', {}, h('code', {}, revealedValue(call.name)), said(call.arguments)))));
    const seconds = item.seconds === 1 ? '1 second' : `${item.seconds} seconds`;
    return h('li', {}, h('details', { class: 'model-saw-turn-details' }, h('summary', {}, `Call ${item.number}: ${item.outcome}, ${seconds}`), body));
}
/** The run's trace, as last read, with what can be done next. */
function shown(runs: RunsPort, threadId: string): HTMLElement[] {
    const trace = runs.current(threadId);
    const load = (label: string): HTMLElement => button(label, () => runs.load(threadId), { variant: 'secondary' });
    switch (trace.kind) {
        case 'unread':
            return [h('p', { class: 'muted text-small' }, INTRO), load('Show what the model saw')];
        case 'loading':
            return [h('p', { class: 'muted text-small', 'aria-hidden': true }, trace.progress), loadingRegion(trace.progress, 'document', 'list')];
        case 'none':
            return [h('p', { class: 'muted text-small' }, trace.detail)];
        case 'failed':
            return [h('p', { class: 'model-saw-failed' }, ...withCommands(trace.detail)), load('Try again')];
        case 'read':
            return trace.turns.length
                ? [h('ol', { class: 'model-saw-turns' }, ...trace.turns.map(turn)), load('Read it again')]
                : [h('p', { class: 'muted text-small' }, EMPTY)];
    }
}
/** The section, for a run's thread in the live app; none for any other. */
export function modelSaw(ctx: AppContext, threadId: string): HTMLElement | null {
    const runs = ctx.runs;
    if (runs === undefined || !runs.has(threadId))
        return null;
    return h('section', { class: 'model-saw', 'aria-label': 'What the model saw' }, h('h4', {}, 'What the model saw'), ...shown(runs, threadId));
}
