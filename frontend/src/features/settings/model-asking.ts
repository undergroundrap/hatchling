// The one way the owner's choices of a model are sent, from Settings and from
// the chat's chip: one at a time, and only for the server and model they were
// shown. A choice names that server, and the broker changes nothing once another
// answers. It doesn't check the model there, so where a choice rests on that, for
// how hard it thinks and for going back to the one set up, the model is read again
// before it's sent.
// What the owner sends meanwhile waits for it (`model-wait.ts`), so it's settled
// in `SETTLED_MS`, whatever Hatchling says.
import type { AppContext } from '../../app/context.js';
import { whereShort } from '../../session/model.js';
import type { ChoiceResult, ModelPort, ModelServerView, ModelState, ModelView, Reasoning, ShownServer } from '../../session/model.js';
/** What's on its way: the button that sent it, what it asks for, and how far it is. */
export interface ModelAsked {
    readonly button: string;
    readonly value: string;
    readonly step: 'checking' | 'sending';
    /** What answers once it's taken: the model, and how hard it thinks where that's what was chosen. */
    readonly to: string;
    readonly thinks: Reasoning | null;
}
/** What came of one: whether it was taken, and what the owner was told. */
export interface ModelEnded {
    readonly isTaken: boolean;
    readonly said: string;
}
/** How long a choice may take, in milliseconds: the reading alone can take seconds. */
export const SETTLED_MS = 15000;
const asking = new WeakMap<ModelPort, ModelAsked>();
/** Why a choice wasn't sent, and the button it's said beside: for the reading the page shows, so it's gone with the next one. */
const unsent = new WeakMap<ModelState, {
    readonly button: string;
    readonly said: string;
}>();
const watching = new Set<(ended: ModelEnded | null) => void>();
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
/** Calls `changed` as a choice sets out, gets on and ends, then with what came of it, from anywhere in the app, until what it returns is called. */
export function watchAsked(changed: (ended: ModelEnded | null) => void): () => void {
    watching.add(changed);
    return () => { watching.delete(changed); };
}
function now(port: ModelPort, asked: ModelAsked | null, ended: ModelEnded | null = null): void {
    if (asked === null)
        asking.delete(port);
    else
        asking.set(port, asked);
    watching.forEach(changed => { changed(ended); });
}
const inUse = (model: ModelView): string | null => model.chosen ?? model.configured;
const same = (one: readonly (string | null)[], other: readonly (string | null)[]): boolean => JSON.stringify(one) === JSON.stringify(other);
/** Where a choice comes from. */
export interface ModelFrom {
    readonly button: string;
    /** Whether the page says beside the button what couldn't be read, while the button's there; else a toast does. */
    readonly beside: boolean;
}
/** One choice: what it asks for, whether the model must be as it was shown, and how it's sent. */
interface Choosing extends ModelFrom {
    readonly value: string;
    readonly to: string;
    readonly thinks: Reasoning | null;
    /** What must still be so of the model on its server, read before it's sent: null when it rests on the server alone, which the broker checks itself. */
    readonly standing: ((model: ModelView) => readonly (string | null)[]) | null;
    readonly send: () => Promise<ChoiceResult>;
}
const CHANGED = 'Nothing was sent: the model or its server was changed somewhere else. Settings shows how it is now.';
const NOT_READ = 'Nothing was sent, as Hatchling didn’t say which model it uses now. Try again once it answers.';
const NOT_SEEN = 'Hatchling refused your choice, and nothing was changed. Another server may answer now than the one you were shown: look again before you choose.';
const NOT_SAID = 'Hatchling hasn’t said whether it took your choice. The model shows here once it does.';
const LET_GO = 'That wasn’t sent: another change to your model is still on its way. Choose again once it’s done.';
/** Sends `choice`, and says what came of it. Whether it was taken. */
async function ask(ctx: AppContext, port: ModelPort, shown: ModelView | null, choice: Choosing): Promise<boolean> {
    const { button, value, to, thinks, standing } = choice;
    const before = modelAsked(port);
    if (before !== null) {
        // The same one pressed twice is on its way already.
        if (before.button !== button || before.value !== value)
            ctx.toast(LET_GO, true);
        return false;
    }
    forgetUnsent(port);
    const settled = port.settling();
    now(port, { button, value, to, thinks, step: standing === null ? 'sending' : 'checking' });
    let timer: ReturnType<typeof setTimeout> | undefined;
    const late = new Promise<'late'>(resolve => { timer = setTimeout(() => { resolve('late'); }, SETTLED_MS); });
    let ended: ModelEnded = { isTaken: false, said: NOT_SAID };
    try {
        ended = await settle(ctx, port, shown, choice, late);
        return ended.isTaken;
    }
    finally {
        clearTimeout(timer);
        settled(ended.isTaken);
        now(port, null, ended);
    }
}
/** Why Hatchling refused a choice made for the server that was `shown`: that another answers now, when it does, and the app shows that one from then on; else what it `usually` means. */
async function whyRefused(port: ModelPort, shown: ShownServer, usually: string, late: Promise<'late'>): Promise<string> {
    const read = await Promise.race([port.check(), late]);
    if (read === 'late' || read.kind !== 'read')
        return NOT_SEEN;
    const { model } = read;
    return same([model.server, model.endpoint], [shown.server, shown.endpoint]) ? usually : `Nothing was changed: another server answers now than the one you were shown. It’s ${inUse(model) ?? 'the model set up there'}, ${whereShort(model.endpoint)}. Choose again if you still want to.`;
}
/** Reads the model where `choice` rests on it, sends `choice` if it's still for what was shown, and says what came of it. Once it's `late`, nothing more is sent. */
async function settle(ctx: AppContext, port: ModelPort, shown: ModelView | null, choice: Choosing, late: Promise<'late'>): Promise<ModelEnded> {
    const { button, standing } = choice;
    const over = (said: string, isTaken = false): ModelEnded => {
        ctx.toast(said, !isTaken);
        return { isTaken, said };
    };
    if (standing !== null && shown !== null) {
        const read = await Promise.race([port.check(), late]);
        if (read === 'late' || read.kind !== 'read') {
            const said = read !== 'late' && read.kind === 'failed' && read.refused !== undefined ? `Nothing was sent. ${read.detail}` : NOT_READ;
            // Settings may have closed since, or show something else.
            if (!choice.beside || document.getElementById(button) === null)
                return over(said);
            unsent.set(port.current(), { button, said });
            return { isTaken: false, said };
        }
        // Another reading may have come since that one.
        const latest = port.current();
        const about = (model: ModelView): readonly (string | null)[] => [model.server, model.endpoint, ...standing(model)];
        const answers = (model: ModelView): readonly (string | null)[] => [model.server, model.endpoint, inUse(model)];
        if (latest.kind !== 'read' || !same(about(latest.model), about(shown)) || !same(answers(latest.model), answers(read.model)))
            return over(CHANGED);
        const asked = modelAsked(port);
        now(port, asked === null ? null : { ...asked, step: 'sending' });
    }
    const result = await Promise.race([choice.send(), late]);
    if (result === 'late')
        return over(NOT_SAID);
    return over(shown !== null && result.isRefusedAsAsked === true ? await whyRefused(port, shown, result.message, late) : result.message, result.ok);
}
/** Uses the model `name` on the server `shown` is on; null goes back to the one set up there. */
export function askForModel(ctx: AppContext, port: ModelPort, shown: ModelView, name: string | null, from: ModelFrom): Promise<boolean> {
    const to = name === shown.configured ? null : name;
    return ask(ctx, port, shown, { ...from, value: name ?? '', to: name ?? shown.configured ?? 'the model set up', thinks: null, standing: to === null ? model => [model.configured] : null, send: () => port.choose(to, shown) });
}
/** Has the model `shown` think as `reasoning` says; null goes back to how it's set up. */
export function askToThink(ctx: AppContext, port: ModelPort, shown: ModelView, reasoning: Reasoning | null, from: ModelFrom): Promise<boolean> {
    const to = reasoning === shown.reasoningConfigured ? null : reasoning;
    return ask(ctx, port, shown, { ...from, value: reasoning ?? '', to: inUse(shown) ?? 'the model set up', thinks: reasoning ?? shown.reasoningConfigured, standing: model => [inUse(model), model.reasoningConfigured], send: () => port.chooseReasoning(to, shown) });
}
/** Switches to the server named `server`, where `name` answers, at `endpoint` as the owner was told: the broker refuses one that has moved. */
export function askToSwitch(ctx: AppContext, port: ModelPort, { label, endpoint, name }: ModelServerView & {
    readonly label: string;
}, from: ModelFrom): Promise<boolean> {
    return ask(ctx, port, null, { ...from, value: label, to: name ?? label, thinks: null, standing: null, send: () => port.switchServer(label, endpoint) });
}
