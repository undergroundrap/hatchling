// The model Hatchling uses, read when the connection opens and whenever the owner
// refreshes it, and chosen by the owner: answered with the model as it then
// stands. Only the broker says what the server has; this app never guesses.
import { refusalOf } from '../../session/refusal.js';
import type { LiveClient, Refusal } from './client.js';
import type { ModelServer as WireServer, ModelState as WireModel } from './protocol/generated.js';
import type { ChoiceResult, ModelPort, ModelServerView, ModelState, ModelView, Reasoning, ShownModel, ShownServer } from '../../session/model.js';
import { isSameServer, modelInUse, THINKING, whatAnswers, whereShort } from '../../session/model.js';
const REFUSED = 'This connection may not read the model.';
const UNEXPECTED = 'Hatchling answered with something else.';
/** Why a choice wasn't kept, by the broker's refusal. */
const NOT_SET: Readonly<Record<Refusal, string>> = {
    bad_request: 'Hatchling didn’t take that model: its server has none by that name.',
    unavailable: 'Hatchling couldn’t keep your choice. If that was about a spending limit, the main chat says so. If not, scheduling may be off, or a write failed: its log says.',
    not_granted: 'This connection may not choose the model.',
    not_connected: 'Not connected.',
};
/** The same for going back to the model set up, which names none to be missing on the server. */
const NOT_BACK: Readonly<Record<Refusal, string>> = {
    ...NOT_SET,
    bad_request: 'Hatchling didn’t take your choice to go back to the model set up. Look again before you choose.',
};
/** Why a switch didn't happen, by the broker's refusal. */
const NOT_SWITCHED: Readonly<Record<Refusal, string>> = {
    bad_request: 'That server isn’t set up to switch to, or it changed since you were shown it: refresh, and look again before you switch.',
    unavailable: 'Hatchling couldn’t switch: its settings don’t let it reach that server, scheduling is off, a write failed, or no spending limit could be set. The main chat says if it was the limit. If not, `hatchling-broker doctor`, run as root, or its log says which.',
    not_granted: 'This connection may not switch the model.',
    not_connected: 'Not connected.',
};
/** Why a thinking choice wasn't kept, by the broker's refusal (WO-063). */
const NOT_THOUGHT: Readonly<Record<Refusal, string>> = {
    bad_request: 'Hatchling couldn’t keep a choice for this model: its server’s address and name are too long to keep.',
    unavailable: 'Hatchling couldn’t keep your choice. It keeps one only when scheduling is on and a model is set; its log says if a write failed.',
    not_granted: 'This connection may not choose how hard the model thinks.',
    not_connected: 'Not connected.',
};
/** A choice not kept, as the broker refused it, in the words `said` has for each: with `bad_request`, another server may answer than the one it was for. */
function notKept(reason: Refusal, said: Readonly<Record<Refusal, string>>): ChoiceResult {
    return { ok: false, message: said[reason], refused: reason === 'bad_request' ? 'as-asked' : 'otherwise' };
}
/** The server a choice is for, as its action names it: each part left out only where the broker said none. */
function madeFor({ server, endpoint }: ShownServer): {
    readonly server?: string;
    readonly endpoint?: string;
} {
    return { ...(server === null ? {} : { server }), ...(endpoint === null ? {} : { endpoint }) };
}
/** What answers once a choice is taken, unless another came after it: the model, and how hard it thinks where that was chosen. */
interface Expected {
    readonly model: string | null;
    readonly thinks?: Reasoning;
    /** What's said when another model answers, before which: a switch says it in its own words. */
    readonly another?: string;
}
/** What's said when another model answers than the one chosen. */
const ANOTHER = 'Hatchling took your choice, but another model answers now.';
/** The same after a switch: that model may have been chosen on the server since, or before, when it was in use already. */
const CHOSEN_THERE = 'Hatchling uses that server, but not the model it’s set up with: another one is chosen there.';
/** How hard the model in use thinks. */
function thinkingOf(model: ModelView): Reasoning {
    return model.reasoningChosen ?? model.reasoningConfigured;
}
/** What was in use instead by the time a choice for the server `shown` was answered, in the owner's words: none when it's what was `expected`. */
function overtakenBy(model: ModelView, shown: ShownServer, expected: Expected): string | null {
    const level = thinkingOf(model);
    const thinks = expected.thinks === undefined ? '' : level === 'disabled' ? ' It answers with thinking off.' : ` It thinks at ${THINKING[level]}.`;
    if (!isSameServer(model, shown))
        return `Hatchling took your choice for the server you were shown, but another server answers now. ${whatAnswers(model)}`;
    if (modelInUse(model) !== expected.model)
        return `${expected.another ?? ANOTHER} ${whatAnswers(model)}${thinks}`;
    return expected.thinks === undefined || expected.thinks === level ? null : `Hatchling took your choice, but how hard the model thinks was changed again since.${thinks}`;
}
/** A server, in the app's word. */
function serverOf(server: WireServer): ModelServerView {
    return { label: server.label ?? null, endpoint: server.endpoint ?? null, name: server.name ?? null };
}
/** The broker's word, in the app's. */
export function modelOf(model: WireModel): ModelView {
    return {
        endpoint: model.endpoint ?? null,
        configured: model.configured ?? null,
        chosen: model.chosen ?? null,
        available: model.available ?? null,
        window: model.window ?? null,
        size: model.size ?? null,
        onCpu: model.on_cpu ?? null,
        other: model.other ? serverOf(model.other) : null,
        switched: model.switched ?? false,
        servers: (model.servers ?? []).map(serverOf),
        server: model.server ?? null,
        reasoningConfigured: model.reasoning_configured ?? 'provider-default',
        reasoningChosen: model.reasoning_chosen ?? null,
    };
}
export class LiveModel implements ModelPort {
    readonly #client: LiveClient;
    readonly #changed: () => void;
    readonly #nextId: () => string;
    #state: ModelState = { kind: 'unread' };
    #ready = false;
    constructor(client: LiveClient, changed: () => void, nextId: () => string) {
        this.#client = client;
        this.#changed = changed;
        this.#nextId = nextId;
        client.subscribe(() => this.#watch());
    }
    current(): ModelState {
        return this.#state;
    }
    async refresh(): Promise<void> {
        this.#state = await this.#read();
        this.#changed();
    }
    async check(): Promise<ModelState> {
        const read = await this.#read();
        if (read.kind === 'read') {
            this.#state = read;
            this.#changed();
        }
        return read;
    }
    settling(): (isTaken: boolean) => void {
        return this.#client.hold();
    }
    async #read(): Promise<ModelState> {
        const reply = await this.#client.request(this.#nextId(), { action: 'read_model' });
        if (reply.kind !== 'answered')
            return { kind: 'failed', detail: reply.detail };
        if (reply.result.result === 'model')
            return { kind: 'read', model: modelOf(reply.result.model) };
        return reply.result.result === 'refused' ? { kind: 'failed', detail: REFUSED, refused: refusalOf(reply.result.reason) } : { kind: 'failed', detail: UNEXPECTED };
    }
    async choose(name: string | null, shown: ShownServer): Promise<ChoiceResult> {
        const reply = await this.#client.request(this.#nextId(), { action: 'set_model', ...(name === null ? {} : { name }), ...madeFor(shown) });
        if (reply.kind !== 'answered')
            return { ok: false, message: reply.detail };
        if (reply.result.result === 'refused')
            return notKept(reply.result.reason, name === null ? NOT_BACK : NOT_SET);
        if (reply.result.result !== 'model')
            return { ok: false, message: UNEXPECTED };
        const model = modelOf(reply.result.model);
        return this.#taken(model, shown, { model: name ?? model.configured }, name === null ? `Back to ${model.configured ?? 'the installed model'}, from your next message.` : `Hatchling uses ${name} from your next message.`);
    }
    async switchServer(server: string, endpoint: string | null): Promise<ChoiceResult> {
        const reply = await this.#client.request(this.#nextId(), { action: 'switch_model_server', other: server !== 'first', server, ...(endpoint === null ? {} : { endpoint }) });
        if (reply.kind !== 'answered')
            return { ok: false, message: reply.detail };
        if (reply.result.result === 'refused')
            return notKept(reply.result.reason, NOT_SWITCHED);
        if (reply.result.result !== 'model')
            return { ok: false, message: UNEXPECTED };
        const model = modelOf(reply.result.model);
        // A switch forgets the model chosen before, so the one set up there answers. One that's chosen was chosen since, or the server was in use already and nothing changed.
        return this.#taken(model, { server, endpoint }, { model: model.configured, another: CHOSEN_THERE }, `Hatchling uses ${model.configured ?? 'the other model'}, ${whereShort(model.endpoint)}, from your next message.`);
    }
    async chooseReasoning(reasoning: Reasoning | null, shown: ShownModel): Promise<ChoiceResult> {
        const reply = await this.#client.request(this.#nextId(), { action: 'set_model_reasoning', ...(reasoning === null ? {} : { reasoning }), ...madeFor(shown) });
        if (reply.kind !== 'answered')
            return { ok: false, message: reply.detail };
        if (reply.result.result === 'refused')
            return notKept(reply.result.reason, NOT_THOUGHT);
        if (reply.result.result !== 'model')
            return { ok: false, message: UNEXPECTED };
        const model = modelOf(reply.result.model);
        const name = modelInUse(model) ?? 'The model';
        return this.#taken(model, shown, { model: modelInUse(shown), thinks: reasoning ?? model.reasoningConfigured }, reasoning === null ? `Back to Hatchling’s setting, ${THINKING[model.reasoningConfigured]}, from your next message.` : `${name} thinks at ${THINKING[reasoning]} from your next message.`);
    }
    /** What came of a choice Hatchling took for the server that was `shown`: `said`, once `model`, as it answers, is what was `expected`. When something else answers, no message goes there by itself. */
    #taken(model: ModelView, shown: ShownServer, expected: Expected, said: string): ChoiceResult {
        this.#state = { kind: 'read', model };
        this.#changed();
        const instead = overtakenBy(model, shown, expected);
        return instead === null ? { ok: true, message: said } : { ok: false, message: instead, overtaken: true };
    }
    /** Read it each time the connection opens. */
    #watch(): void {
        const ready = this.#client.connection().kind === 'ready';
        if (ready && !this.#ready)
            void this.refresh();
        this.#ready = ready;
    }
}
