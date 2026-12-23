// The one way the owner's choices of a model are sent, from Settings and from
// the chat's chip: one at a time, and only for the server and model they were
// shown. A choice names no server, so the model is read again before it's sent.
import type { AppContext } from '../../app/context.js';
import type { CommandResult } from '../../protocol/models.js';
import type { ModelPort, ModelState, ModelView, Reasoning } from '../../session/model.js';
/** What's on its way: the button that sent it, what it asks for, and how far it is. */
export interface ModelAsked {
    readonly button: string;
    readonly value: string;
    readonly step: 'checking' | 'sending';
}
const asking = new WeakMap<ModelPort, ModelAsked>();
/** Why a choice wasn't sent, and the button it's said beside: for the reading the page shows, so it's gone with the next one. */
const unsent = new WeakMap<ModelState, {
    readonly button: string;
    readonly said: string;
}>();
const watching = new Set<() => void>();
/** What's on its way to change `port`'s model, if anything is. */
export function modelAsked(port: ModelPort | undefined): ModelAsked | null {
    return port === undefined ? null : asking.get(port) ?? null;
}
/** What's said beside `button`, whose choice wasn't sent as the model couldn't be read first. */
export function modelUnsent(port: ModelPort | undefined, button?: string): string | null {
    const note = port === undefined ? undefined : unsent.get(port.current());
    return note === undefined || (button !== undefined && note.button !== button) ? null : note.said;
}
/** Lets go of what's said beside a button: Settings closed. */
export function forgetUnsent(port: ModelPort | undefined): void {
    if (port !== undefined)
        unsent.delete(port.current());
}
/** Calls `changed` as a choice sets out, gets on and ends, from anywhere in the app, until what it returns is called. */
export function watchAsked(changed: () => void): () => void {
    watching.add(changed);
    return () => { watching.delete(changed); };
}
function now(port: ModelPort, asked: ModelAsked | null): void {
    if (asked === null)
        asking.delete(port);
    else
        asking.set(port, asked);
    watching.forEach(changed => { changed(); });
}
const inUse = (model: ModelView): string | null => model.chosen ?? model.configured;
const same = (one: readonly (string | null)[], other: readonly (string | null)[]): boolean => JSON.stringify(one) === JSON.stringify(other);
/** Where a choice comes from. */
export interface ModelFrom {
    readonly button: string;
    /** Whether what couldn't be read is said beside the button, by the page; else in a toast. */
    readonly beside: boolean;
}
/** One choice: what it asks for, whether the model must be as it was shown, and how it's sent. */
interface Choosing extends ModelFrom {
    readonly value: string;
    /** What must still be so of the model on its server: null when the broker checks where it goes itself. */
    readonly standing: ((model: ModelView) => readonly (string | null)[]) | null;
    readonly send: () => Promise<CommandResult>;
}
const CHANGED = 'Nothing was sent: the model or its server was changed somewhere else. Settings shows how it is now.';
const LET_GO = 'That wasn’t sent: another change to your model is still on its way. Choose again once it’s done.';
/** Sends `choice`, and says what came of it. Whether it was taken. */
async function ask(ctx: AppContext, port: ModelPort, shown: ModelView | null, choice: Choosing): Promise<boolean> {
    const { button, value, standing } = choice;
    const before = modelAsked(port);
    if (before !== null) {
        // The same one pressed twice is on its way already.
        if (before.button !== button || before.value !== value)
            ctx.toast(LET_GO, true);
        return false;
    }
    forgetUnsent(port);
    now(port, { button, value, step: standing === null ? 'sending' : 'checking' });
    try {
        if (standing !== null && shown !== null) {
            const read = await port.check();
            if (read.kind !== 'read') {
                const said = read.kind === 'failed' && read.refused !== undefined ? `Nothing was sent. ${read.detail}` : 'Nothing was sent, as Hatchling didn’t say which model it uses now. Try again once it answers.';
                if (choice.beside)
                    unsent.set(port.current(), { button, said });
                else
                    ctx.toast(said, true);
                return false;
            }
            // Another reading may have come since that one.
            const latest = port.current();
            const about = (model: ModelView): readonly (string | null)[] => [model.server, model.endpoint, ...standing(model)];
            const answers = (model: ModelView): readonly (string | null)[] => [model.server, model.endpoint, inUse(model)];
            if (latest.kind !== 'read' || !same(about(latest.model), about(shown)) || !same(answers(latest.model), answers(read.model))) {
                ctx.toast(CHANGED, true);
                return false;
            }
            now(port, { button, value, step: 'sending' });
        }
        const result = await choice.send();
        ctx.toast(result.message, !result.ok);
        return result.ok;
    }
    finally {
        now(port, null);
    }
}
/** Uses the model `name` on the server `shown` is on; null goes back to the one set up there. */
export function askForModel(ctx: AppContext, port: ModelPort, shown: ModelView, name: string | null, from: ModelFrom): Promise<boolean> {
    const to = name === shown.configured ? null : name;
    return ask(ctx, port, shown, { ...from, value: name ?? '', standing: model => to === null ? [model.configured] : [], send: () => port.choose(to) });
}
/** Has the model `shown` think as `reasoning` says; null goes back to how it's set up. */
export function askToThink(ctx: AppContext, port: ModelPort, shown: ModelView, reasoning: Reasoning | null, from: ModelFrom): Promise<boolean> {
    const to = reasoning === shown.reasoningConfigured ? null : reasoning;
    return ask(ctx, port, shown, { ...from, value: reasoning ?? '', standing: model => [inUse(model), model.reasoningConfigured], send: () => port.chooseReasoning(to) });
}
/** Switches to the server named `server`, at `endpoint` as the owner was told: the broker refuses one that has moved. */
export function askToSwitch(ctx: AppContext, port: ModelPort, server: string, endpoint: string | null, from: ModelFrom): Promise<boolean> {
    return ask(ctx, port, null, { ...from, value: server, standing: null, send: () => port.switchServer(server, endpoint) });
}
