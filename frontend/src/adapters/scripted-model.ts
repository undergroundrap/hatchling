// The local preview's model (#766): no model runs here, so a choice changes
// only what the composer's chip and its menu show. They're shown with a sample
// of a connected Hatchling's models, so the design can be reviewed.
import type { CommandResult } from '../protocol/models.js';
import type { ChoiceResult, ModelPort, ModelState, ModelView, Reasoning, ShownModel, ShownServer } from '../session/model.js';
const LOCAL = { label: 'first', endpoint: 'http://localhost:11434/v1', name: 'gemma4:12b' };
const HOSTED = { label: 'openrouter', endpoint: 'https://openrouter.ai/api/v1', name: 'sample/hosted-model' };
/** What the preview starts with: a local model in use, another beside it, and a hosted one set up. */
export const SAMPLE_MODEL: ModelView = {
    endpoint: LOCAL.endpoint,
    configured: LOCAL.name,
    chosen: null,
    available: ['gemma4:12b', 'qwen3.5:9b'],
    window: 65536,
    size: null,
    onCpu: null,
    other: HOSTED,
    switched: false,
    servers: [LOCAL, HOSTED],
    server: LOCAL.label,
    reasoningConfigured: 'provider-default',
    reasoningChosen: null,
};
const CHANGED: CommandResult = { ok: true, message: 'Changed in the local preview. No model runs here.' };
export class ScriptedModel implements ModelPort {
    #model: ModelView = SAMPLE_MODEL;
    current(): ModelState {
        return { kind: 'read', model: this.#model };
    }
    refresh(): Promise<void> {
        return Promise.resolve();
    }
    check(): Promise<ModelState> {
        return Promise.resolve(this.current());
    }
    settling(): () => void {
        return () => undefined;
    }
    choose(name: string | null, _shown: ShownServer): Promise<ChoiceResult> {
        // How hard to think is chosen for one model alone.
        return this.#now({ chosen: name, reasoningChosen: null });
    }
    switchServer(server: string, _endpoint: string | null): Promise<ChoiceResult> {
        const hosted = server === HOSTED.label;
        const to = hosted ? HOSTED : LOCAL;
        return this.#now({ endpoint: to.endpoint, configured: to.name, chosen: null, available: hosted ? null : SAMPLE_MODEL.available, other: hosted ? LOCAL : HOSTED, switched: hosted, server: to.label, reasoningChosen: null });
    }
    chooseReasoning(reasoning: Reasoning | null, _shown: ShownModel): Promise<ChoiceResult> {
        return this.#now({ reasoningChosen: reasoning });
    }
    #now(change: Partial<ModelView>): Promise<CommandResult> {
        this.#model = { ...this.#model, ...change };
        return Promise.resolve(CHANGED);
    }
}
