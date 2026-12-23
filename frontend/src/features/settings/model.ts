// The Model section of Settings: the model Hatchling uses, where it answers, how
// it fits this machine, and the models its server has to choose from. A choice
// is used from the next message on, with no file to edit and no restart. The
// servers are the operator's to set up: with two, a local one and a hosted one
// say, the owner switches between them here, after saying yes to where their
// words will go.
import type { AppContext } from '../../app/context.js';
import { h, valueOf } from '../../components/dom.js';
import { button, field, selectField } from '../../components/ui.js';
import { hostOf, onThisMachine, REASONING, THINKING, whereShort } from '../../session/model.js';
import { NOT_READ } from './general-standing.js';
import type { ModelPort, ModelServerView, ModelView, Reasoning } from '../../session/model.js';
/** The model runs call: the owner's choice, else the installed one. */
export function inUse(model: ModelView): string | null {
    return model.chosen ?? model.configured;
}
/** `bytes` as gigabytes, to a tenth. */
function gigabytes(bytes: number): string {
    return `${(bytes / 1e9).toFixed(1)} GB`;
}
/** The model in use, its window and how it fits, in a sentence. */
export function fitLine(model: ModelView): string {
    const window = model.window === null ? 'Its window is known once the model has loaded.' : `A ${model.window.toLocaleString('en')}-token window.`;
    if (model.size === null || model.onCpu === null)
        return window;
    if (model.onCpu === 0)
        return `${window} All on the GPU (${gigabytes(model.size)}).`;
    return `${window} ${gigabytes(model.onCpu)} of its ${gigabytes(model.size)} runs on the CPU, more slowly: free the GPU’s memory, or give it a smaller window.`;
}
/** Where the model in use came from, in a sentence. */
export function sourceLine(model: ModelView): string {
    if (model.chosen === null)
        return model.switched ? 'The model set up on this server.' : 'The model Hatchling was installed with.';
    if (model.configured === null)
        return 'You chose it.';
    return model.switched ? `You chose it; this server was set up with ${model.configured}.` : `You chose it; Hatchling was installed with ${model.configured}.`;
}
/** Where the owner's words go with the model in use, in a sentence. */
export function whereLine(model: ModelView): string {
    if (model.endpoint === null)
        return 'No server is set for it.';
    return onThisMachine(model.endpoint) ? 'It answers on this machine: your words stay here.' : `It answers at ${hostOf(model.endpoint)}: your words go to its provider.`;
}
/** How hard the model in use thinks, and whose setting that is, in a sentence (WO-063). */
export function thinkingLine(model: ModelView): string {
    const set = THINKING[model.reasoningConfigured];
    if (model.reasoningChosen === null)
        return `It thinks as Hatchling is set up: ${set}.`;
    return `You chose ${THINKING[model.reasoningChosen]} for this model; Hatchling is set up with ${set}.`;
}
/** What a level costs, and what may not heed it. */
export const THINKING_NOTE = 'Through OpenRouter, a level is a share of each answer’s output limit: higher thinks more, takes longer and costs more. A server that won’t take a setting refuses the request, and the chat says so. A model Ollama serves may heed only off.';
/** Each setting as the picker offers it: the default as the chat names it. */
export function thinkingLabel(reasoning: Reasoning): string {
    if (reasoning === 'provider-default')
        return 'Default (the model decides)';
    const words = THINKING[reasoning];
    return `${words.charAt(0).toUpperCase()}${words.slice(1)}`;
}
/** The setting `value` names, if it names one. */
export function reasoningOf(value: string): Reasoning | null {
    return REASONING.find(reasoning => reasoning === value) ?? null;
}
/** How hard the model in use thinks, and the owner's choice of it, for this model alone. */
function thinking(ctx: AppContext, port: ModelPort, model: ModelView, refresh: () => void): HTMLElement {
    const current = model.reasoningChosen ?? model.reasoningConfigured;
    const select = selectField('How hard it thinks', 'reasoning', REASONING.map(reasoning => ({ value: reasoning, label: thinkingLabel(reasoning) })), current);
    const form = h('form', { class: 'model-choice', 'aria-label': 'Choose how hard the model thinks' }, select, h('button', { class: 'button primary', type: 'submit' }, 'Think this way'));
    const said = (result: {
        ok: boolean;
        message: string;
    }): void => {
        ctx.toast(result.message, !result.ok);
        refresh();
    };
    form.addEventListener('submit', (event) => {
        event.preventDefault();
        const reasoning = reasoningOf(valueOf(form, 'reasoning'));
        if (reasoning === null) {
            ctx.toast('Choose how hard the model thinks.', true);
            return;
        }
        if (reasoning === current) {
            ctx.toast('It already thinks that way.', false);
            return;
        }
        void port.chooseReasoning(reasoning === model.reasoningConfigured ? null : reasoning).then(said);
    });
    const back = model.reasoningChosen === null ? [] : [h('div', { class: 'feed-prompt-actions' }, button('Back to Hatchling’s setting', () => { void port.chooseReasoning(null).then(said); }, { variant: 'link' }))];
    return h('div', { class: 'model-thinking' }, form, h('div', { class: 'model-foot' }, h('div', { class: 'model-hint' }, h('p', {}, thinkingLine(model)), h('details', { class: 'more-said' }, h('summary', {}, 'What a level changes'), h('p', {}, THINKING_NOTE))), ...back));
}
/** What switching to `other` asks the owner first: a title, and what changes. */
export function switchAsk(other: ModelServerView): {
    title: string;
    description: string;
} {
    const name = other.name ?? 'the other model';
    const kept = 'Hatchling keeps your conversation, memory, goals and schedules either way, and you can switch back here any time.';
    if (onThisMachine(other.endpoint))
        return { title: `Switch to ${name}, on this machine?`, description: `From your next message, ${name} answers on this machine, and your words stay here. ${kept}` };
    const host = other.endpoint === null ? 'its server' : hostOf(other.endpoint);
    return { title: `Send your words to ${host}?`, description: `From now on, what you say to Hatchling, what you’ve already said to it, and what it remembers and reads for you go to ${host} for ${name} to answer, under its provider’s terms. ${kept}` };
}
/** The servers the operator set up besides the one in use: those with a name to switch by. */
export function otherServersOf(model: ModelView): (ModelServerView & {
    label: string;
})[] {
    return model.servers.filter((server): server is ModelServerView & {
        label: string;
    } => server.label !== null && server.label !== model.server);
}
/** What `server` is called: its model, and the server's own name when two share it. */
export function serverTitle(model: ModelView, server: ModelServerView): string {
    const name = server.name ?? 'another model';
    const shared = model.servers.filter(each => each.name === server.name).length > 1;
    return shared ? `${name} (${server.label ?? 'unnamed'})` : name;
}
/** Every other server the operator set up, by name, each with the switch to it (WO-066). */
function otherServers(ctx: AppContext, port: ModelPort, model: ModelView, refresh: () => void): HTMLElement {
    const titleOf = (server: ModelServerView): string => serverTitle(model, server);
    const rows = otherServersOf(model).map((server) => {
        const ask = switchAsk(server);
        return h('div', { class: 'model-server' }, h('p', {}, `${titleOf(server)}, ${whereShort(server.endpoint)}.`), button(`Switch to ${titleOf(server)}`, () => ctx.dialogs.confirm(ask.title, ask.description, () => {
            // To the server where the dialog said the words go, and only there.
            void port.switchServer(server.label, server.endpoint).then((result) => {
                ctx.toast(result.message, !result.ok);
                refresh();
            });
        }, { label: 'Switch' })));
    });
    return h('div', { class: 'model-switch' }, h('p', { class: 'model-facts' }, 'Also set up. You don’t have to pick one for good: switch whenever the work calls for it.'), ...rows);
}
/** The choice: the server's models when it lists them, else a model's id to type. */
function chooser(ctx: AppContext, port: ModelPort, model: ModelView, refresh: () => void): HTMLElement {
    const current = inUse(model) ?? '';
    const options = (model.available ?? []).map(id => ({ value: id, label: id }));
    const input = model.available !== null && options.length > 0
        ? selectField('Change the model', 'model', options.some(option => option.value === current) ? options : [{ value: current, label: `${current} (not on the server)` }, ...options], current)
        : field('Change the model', 'model', current, { placeholder: 'The model’s id on its server' });
    const form = h('form', { class: 'model-choice', 'aria-label': 'Choose the model' }, input, h('button', { class: 'button primary', type: 'submit' }, 'Use this model'));
    form.addEventListener('submit', (event) => {
        event.preventDefault();
        const name = valueOf(form, 'model').trim();
        if (!name) {
            ctx.toast('Choose a model, or type its id on the server.', true);
            return;
        }
        void port.choose(name === model.configured ? null : name).then((result) => {
            ctx.toast(result.message, !result.ok);
            refresh();
        });
    });
    return form;
}
/** The Model section, from what `ctx`'s model port last read; `refresh` draws Settings again. `quiet` when the page already says why it isn't read. */
export function liveModel(ctx: AppContext, refresh: () => void, quiet = false): HTMLElement {
    const port = ctx.model;
    const state = port?.current();
    const group = h('div', { class: 'settings-group model-group' });
    if (quiet)
        group.append(h('p', { class: 'muted' }, NOT_READ));
    else if (!port || state === undefined || state.kind === 'unread')
        group.append(h('p', {}, 'Reading your model…'));
    else if (state.kind === 'failed')
        group.append(h('p', {}, `Hatchling couldn’t read the model: ${state.detail}`));
    else if (state.model.endpoint === null)
        // No server to ask, so nothing to choose from: only the commands over this section help.
        group.append(h('span', { class: 'row-title' }, 'No model is set'), h('div', { class: 'model-foot' }, h('p', { class: 'model-hint' }, 'Set one up with a command above, then refresh.'), h('div', { class: 'feed-prompt-actions' }, button('Refresh', () => { void port.refresh().then(refresh); }))));
    else {
        const model = state.model;
        group.append(h('div', { class: 'model-head' }, h('span', { class: 'row-title' }, inUse(model) ?? 'No model is set'), h('code', { class: 'model-endpoint' }, state.model.endpoint)), h('p', { class: 'model-facts' }, inUse(model) === null ? whereLine(model) : `${sourceLine(model)} ${whereLine(model)} ${fitLine(model)}`), chooser(ctx, port, model, refresh));
        const hint = h('p', { class: 'model-hint' }, model.available === null
            ? 'Its server doesn’t list its models here: type the id it gives the model.'
            : 'These are the models on its server. To add one, fetch it there (for Ollama, ollama pull), then refresh.');
        const actions = h('div', { class: 'feed-prompt-actions' }, button('Refresh', () => { void port.refresh().then(refresh); }));
        if (model.chosen !== null && model.configured !== null)
            actions.append(button(`Back to ${model.configured}`, () => {
                void port.choose(null).then((result) => {
                    ctx.toast(result.message, !result.ok);
                    refresh();
                });
            }, { variant: 'link' }));
        group.append(h('div', { class: 'model-foot' }, hint, actions));
        // How hard it thinks is chosen for a model on a server: with none set,
        // there's nothing to choose it for.
        if (inUse(model) !== null)
            group.append(thinking(ctx, port, model, refresh));
        // Every server, when there's more than one to switch between.
        if (model.servers.length > 0)
            group.append(otherServers(ctx, port, model, refresh));
    }
    return h('section', { class: 'general-section' }, h('h3', {}, 'Model'), group);
}
