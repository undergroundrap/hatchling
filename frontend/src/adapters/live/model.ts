// The model Hatchling uses, read when the connection opens and whenever the owner
// refreshes it, and chosen by the owner: answered with the model as it then
// stands. Only the broker says what the server has; this app never guesses.
import { refusalOf } from '../../session/refusal.js';
import type { LiveClient, Refusal } from './client.js';
import type { ModelServer as WireServer, ModelState as WireModel } from './protocol/generated.js';
import type { CommandResult } from '../../protocol/models.js';
import type { ModelPort, ModelServerView, ModelState, ModelView, Reasoning } from '../../session/model.js';
import { THINKING, whereShort } from '../../session/model.js';
const REFUSED = 'This connection may not read the model.';
const UNEXPECTED = 'Hatchling answered with something else.';
/** Why a choice wasn't kept, by the broker's refusal. */
const NOT_SET: Readonly<Record<Refusal, string>> = {
    bad_request: 'Hatchling didn’t take that model: its server has none by that name.',
    unavailable: 'Hatchling couldn’t keep your choice. If that was about a spending limit, the main chat says so. If not, scheduling may be off, or a write failed: its log says.',
    not_granted: 'This connection may not choose the model.',
    not_connected: 'Not connected.',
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
    async choose(name: string | null): Promise<CommandResult> {
        const reply = await this.#client.request(this.#nextId(), { action: 'set_model', ...(name === null ? {} : { name }) });
        if (reply.kind !== 'answered')
            return { ok: false, message: reply.detail };
        if (reply.result.result === 'refused')
            return { ok: false, message: NOT_SET[reply.result.reason] };
        if (reply.result.result !== 'model')
            return { ok: false, message: UNEXPECTED };
        const model = modelOf(reply.result.model);
        this.#state = { kind: 'read', model };
        this.#changed();
        return { ok: true, message: name === null ? `Back to ${model.configured ?? 'the installed model'}, from your next message.` : `Hatchling uses ${name} from your next message.` };
    }
    async switchServer(server: string, endpoint: string | null): Promise<CommandResult> {
        const reply = await this.#client.request(this.#nextId(), { action: 'switch_model_server', other: server !== 'first', server, ...(endpoint === null ? {} : { endpoint }) });
        if (reply.kind !== 'answered')
            return { ok: false, message: reply.detail };
        if (reply.result.result === 'refused')
            return { ok: false, message: NOT_SWITCHED[reply.result.reason] };
        if (reply.result.result !== 'model')
            return { ok: false, message: UNEXPECTED };
        const model = modelOf(reply.result.model);
        this.#state = { kind: 'read', model };
        this.#changed();
        return { ok: true, message: `Hatchling uses ${model.configured ?? 'the other model'}, ${whereShort(model.endpoint)}, from your next message.` };
    }
    async chooseReasoning(reasoning: Reasoning | null): Promise<CommandResult> {
        const reply = await this.#client.request(this.#nextId(), { action: 'set_model_reasoning', ...(reasoning === null ? {} : { reasoning }) });
        if (reply.kind !== 'answered')
            return { ok: false, message: reply.detail };
        if (reply.result.result === 'refused')
            return { ok: false, message: NOT_THOUGHT[reply.result.reason] };
        if (reply.result.result !== 'model')
            return { ok: false, message: UNEXPECTED };
        const model = modelOf(reply.result.model);
        this.#state = { kind: 'read', model };
        this.#changed();
        const name = model.chosen ?? model.configured ?? 'The model';
        return { ok: true, message: reasoning === null ? `Back to Hatchling’s setting, ${THINKING[model.reasoningConfigured]}, from your next message.` : `${name} thinks at ${THINKING[reasoning]} from your next message.` };
    }
    /** Read it each time the connection opens. */
    #watch(): void {
        const ready = this.#client.connection().kind === 'ready';
        if (ready && !this.#ready)
            void this.refresh();
        this.#ready = ready;
    }
}
