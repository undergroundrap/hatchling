// The model Hatchling uses, and the ones its server has: what the owner chooses
// from in Settings. The servers, where the owner's words go, are the operator's
// to set up: when they set up two, a local one and a hosted one say, the owner
// switches between them here.
import type { ReadRefusal } from './refusal.js';
import type { CommandResult } from '../protocol/models.js';
/** The model, as the broker last said. */
export interface ModelView {
    /** The model's server, as the operator set it. */
    readonly endpoint: string | null;
    /** The model the operator installed with. */
    readonly configured: string | null;
    /** The model the owner chose, used over the installed one. */
    readonly chosen: string | null;
    /** The models the server has, when it lists them: a local server does. */
    readonly available: readonly string[] | null;
    /** The window of the model in use, in tokens, when it's known. */
    readonly window: number | null;
    /** All the model in use takes, in bytes, when it's loaded and its server says. */
    readonly size: number | null;
    /** How much of that runs on the CPU, more slowly. */
    readonly onCpu: number | null;
    /** The other server the operator set up, to switch to: none when there's one. */
    readonly other: ModelServerView | null;
    /** Whether the owner switched to the operator's other server. */
    readonly switched: boolean;
    /** Every server the operator set up, the first first, each by its name: empty when there's one (WO-066). */
    readonly servers: readonly ModelServerView[];
    /** The name of the server in use, one of `servers`': none when they're empty. */
    readonly server: string | null;
    /** How hard the operator set the server in use to think (#877). */
    readonly reasoningConfigured: Reasoning;
    /** How hard the owner chose the model in use to think, used over the operator's (WO-063): none when they haven't. */
    readonly reasoningChosen: Reasoning | null;
}
/** How hard a model is asked to think: its server's default, off, or a level, least first. */
export type Reasoning = 'provider-default' | 'disabled' | 'minimal' | 'low' | 'medium' | 'high' | 'xhigh' | 'max';
/** Every setting, in the order the owner is offered them. */
export const REASONING: readonly Reasoning[] = ['provider-default', 'disabled', 'minimal', 'low', 'medium', 'high', 'xhigh', 'max'];
/** Each setting in the owner's words. */
export const THINKING: Readonly<Record<Reasoning, string>> = {
    'provider-default': 'the model’s default',
    disabled: 'off',
    minimal: 'minimal',
    low: 'low',
    medium: 'medium',
    high: 'high',
    xhigh: 'extra high',
    max: 'the most',
};
/** A model's server the operator set up, and the model on it. */
export interface ModelServerView {
    /** The name the operator gave it: `first`, `other`, or its file's. */
    readonly label: string | null;
    readonly endpoint: string | null;
    readonly name: string | null;
}
/** The server the owner was shown as they chose, by its name and address: a choice is for that one alone (#1441). */
export type ShownServer = Pick<ModelView, 'server' | 'endpoint'>;
/** The model the owner was shown as they chose how hard it thinks, and its server. */
export type ShownModel = ShownServer & Pick<ModelView, 'configured' | 'chosen'>;
/** The model in use: the one the owner chose, else the one set up. */
export function modelInUse(model: Pick<ModelView, 'configured' | 'chosen'>): string | null {
    return model.chosen ?? model.configured;
}
/** What came of a choice sent for a `ShownServer`. */
export type ChoiceResult = CommandResult & {
    /** Set when Hatchling refused the choice. `as-asked`, as one it can't take: another server may answer now than the one shown, which it doesn't say itself, so the model is read again before the owner is told why. */
    readonly refused?: 'as-asked' | 'otherwise';
    /** Set when Hatchling took the choice, and by its answer something else was in use: another server, another model, or another level for it. */
    readonly overtaken?: true;
};
/** The address a server is told by: this machine's by its name, also where it was written by number, as the broker counts it. */
function addressOf(endpoint: string | null): string | null {
    return endpoint?.replace(/^http:\/\/127\.0\.0\.1(?=[:/]|$)/u, 'http://localhost') ?? null;
}
/** Whether both are one server, as the broker tells them apart: by name and address, and one that was alone, so shown with no name, is the first. */
export function isSameServer(one: ShownServer, other: ShownServer): boolean {
    return (one.server ?? 'first') === (other.server ?? 'first') && addressOf(one.endpoint) === addressOf(other.endpoint);
}
/** What answers now, in a sentence, for an owner who was shown another server. */
export function whatAnswers(model: ModelView): string {
    return `It’s ${modelInUse(model) ?? 'the model set up there'}, ${whereShort(model.endpoint)}.`;
}
/** The model as last read: not yet, couldn't be, or what the broker said. */
export type ModelState = {
    readonly kind: 'unread';
} | {
    readonly kind: 'failed';
    readonly detail: string;
    /** Set when Hatchling answered, and refused. */
    readonly refused?: ReadRefusal;
} | {
    readonly kind: 'read';
    readonly model: ModelView;
};
export interface ModelPort {
    current(): ModelState;
    /** Read it again from the broker: the server's list, and the model's window and fit. */
    refresh(): Promise<void>;
    /** Read it again before a choice is sent, and say what came: what was read before stays when it can't be. */
    check(): Promise<ModelState>;
    /** A choice sets out: what would start the agent waits until what this returns is called, with whether the choice was taken. */
    settling(): (isTaken: boolean) => void;
    /** Use `name`, on the server that was `shown`, from the next run on; null goes back to the installed model. The broker changes nothing once another server answers. */
    choose(name: string | null, shown: ShownServer): Promise<ChoiceResult>;
    /** Switch to the server the operator set up named `server`, `first` back to the first (WO-066); `endpoint` is where the owner was told it answers, and the broker refuses a server that has moved since. */
    switchServer(server: string, endpoint: string | null): Promise<ChoiceResult>;
    /** Ask the model in use to think as `reasoning` says from the next run on; null goes back to the operator's setting (WO-063). For the server that was `shown`, as `choose`; the broker doesn't check the model on it, so when the answer is another one's, it says so. */
    chooseReasoning(reasoning: Reasoning | null, shown: ShownModel): Promise<ChoiceResult>;
}
/** Whether `endpoint` is a server on this machine: the owner's words stay here. */
export function onThisMachine(endpoint: string | null): boolean {
    return endpoint !== null && /^http:\/\/(localhost|127\.0\.0\.1)(:\d+)?(\/|$)/.test(endpoint);
}
/** The host `endpoint` names, or the endpoint itself when it names none. */
export function hostOf(endpoint: string): string {
    try {
        return new URL(endpoint).hostname || endpoint;
    }
    catch {
        return endpoint;
    }
}
/** Whether `endpoint` is OpenRouter's: it passes what it's sent on to the company that runs the model. */
export function throughOpenRouter(endpoint: string | null): boolean {
    return endpoint !== null && /(^|\.)openrouter\.ai$/u.test(hostOf(endpoint));
}
/** Whose server a hosted one is, by its own name and port over HTTPS: none when that doesn't say. */
function companyOf(address: URL): string | null {
    if (address.protocol !== 'https:' || address.port !== '')
        return null;
    const host = address.hostname;
    return host === 'openrouter.ai' ? 'OpenRouter' : host === 'api.openai.com' || host.endsWith('.api.openai.com') ? 'OpenAI' : host === 'api.anthropic.com' ? 'Anthropic' : null;
}
/**
 * Who answers `model`, in a few words, and nothing that isn't known. A server
 * here is called Ollama at Ollama's own port once it has said, as only Ollama
 * does, what the model it loaded takes; any other is its host and port.
 */
export function whoAnswers(model: Pick<ModelView, 'endpoint' | 'size'>): string {
    if (model.endpoint === null || !URL.canParse(model.endpoint))
        return model.endpoint ?? 'No server';
    const address = new URL(model.endpoint);
    if (!onThisMachine(model.endpoint))
        return companyOf(address) ?? address.host;
    return `${address.port === '11434' && model.size !== null ? 'Ollama' : address.host} on this machine`;
}
/** Where a model at `endpoint` answers, in a few words. */
export function whereShort(endpoint: string | null): string {
    if (endpoint === null)
        return 'on its server';
    return onThisMachine(endpoint) ? 'on this machine' : `hosted at ${hostOf(endpoint)}`;
}
