// The chip under the composer (#766): the model your next message goes to and
// how hard it thinks, with a menu to change either without leaving the chat.
// A server the operator set up is one click further: the menu asks before your
// words go anywhere new, in the words Settings asks in.
import type { AppContext } from '../../app/context.js';
import { h } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { button, menu } from '../../components/ui.js';
import type { IconName } from '../../protocol/models.js';
import { onThisMachine, REASONING, whereShort } from '../../session/model.js';
import type { ModelPort, ModelView, Reasoning } from '../../session/model.js';
import { askForModel, askToSwitch, askToThink, modelAsked } from '../settings/model-asking.js';
import type { ModelAsked } from '../settings/model-asking.js';
import { inUse, otherServersOf, serverTitle, switchAsk, thinkingLabel } from '../settings/model.js';
import { changingTo, modelWords } from './model-wait.js';
const WAITS = 'Your next message waits until the model has changed.';
/** The levels the menu offers; Settings has every one. */
const OFFERED: readonly Reasoning[] = ['provider-default', 'disabled', 'low', 'medium', 'high'];
/** A row of the menu. */
export interface ChipChoice {
    readonly label: string;
    readonly icon: IconName;
    readonly action: () => void;
    /** Whether it's the one in use, for a row that's one of several to pick from. */
    readonly checked?: boolean;
    /** The heading of the group it begins. */
    readonly heading?: string;
    readonly separatorBefore?: boolean;
}
/** How hard the model in use is asked to think. */
function thinks(model: ModelView): Reasoning {
    return model.reasoningChosen ?? model.reasoningConfigured;
}
/** The chip's words: the model, and how hard it thinks when that isn't left to it. */
export function chipLabel(model: ModelView, name: string): string {
    return modelWords(name, thinks(model));
}
/** What the chip says when it's pointed at: where the next message goes, and which model answered last when it was another. */
export function chipTitle(model: ModelView, name: string, answered: string | null): string {
    const next = `Your next message goes to ${name}, ${whereShort(model.endpoint)}.`;
    return answered === null || answered === name ? next : `${next} The last answer was ${answered}’s.`;
}
/** What the chip says now, and what more when it's pointed at: the choice on its way, if one is, as the next message waits for it. */
export function chipSays(model: ModelView, name: string, answered: string | null, asked: ModelAsked | null): {
    readonly words: string;
    readonly title: string;
} {
    return asked === null ? { words: chipLabel(model, name), title: chipTitle(model, name, answered) } : { words: changingTo(asked), title: WAITS };
}
/** The menu's rows: the server's models, the other servers, how hard the model thinks, and Settings. */
export function chipChoices(ctx: AppContext, port: ModelPort, model: ModelView, name: string): ChipChoice[] {
    // As Settings sends them: one at a time, and only for the server and model the menu shows.
    const from = { button: 'model-menu', beside: false };
    const said = (): void => { ctx.render(); };
    const listed = model.available ?? [];
    const models = (listed.includes(name) ? listed : [name, ...listed]).map((id): ChipChoice => ({ label: id, icon: 'check', checked: id === name, action: () => {
            if (id !== name)
                void askForModel(ctx, port, model, id, from).then(said);
        } }));
    const servers = otherServersOf(model).map((server): ChipChoice => ({ label: `${serverTitle(model, server)}, ${whereShort(server.endpoint)}`, icon: onThisMachine(server.endpoint) ? 'laptop' : 'globe', action: () => {
            const ask = switchAsk(server);
            // To the server where the dialog said the words go, and only there.
            ctx.dialogs.confirm(ask.title, ask.description, () => { void askToSwitch(ctx, port, server, from).then(said); }, { label: 'Switch' });
        } }));
    const level = thinks(model);
    const levels = model.endpoint === null ? [] : REASONING.filter(each => OFFERED.includes(each) || each === level).map((each): ChipChoice => ({ label: thinkingLabel(each), icon: 'check', checked: each === level, action: () => {
            if (each !== level)
                void askToThink(ctx, port, model, each, from).then(said);
        } }));
    const group = (heading: string, rows: readonly ChipChoice[]): ChipChoice[] => rows.map((row, index) => index === 0 ? { ...row, heading, separatorBefore: true } : row);
    return [...group('Model', models), ...group('Switch to', servers), ...group('Thinking', levels), { label: 'Model settings', icon: 'settings', separatorBefore: true, action: () => ctx.openSettings('general') }];
}
/** The chip: its menu when the app knows the model in use, else the model that answered, opening Settings. */
export function modelChip(ctx: AppContext, answered: string | null): HTMLElement | null {
    const state = ctx.model?.current();
    const name = state?.kind === 'read' ? inUse(state.model) : null;
    // On its way, a choice shows at once: the next message waits for it.
    const asked = modelAsked(ctx.model);
    if (!ctx.model || state?.kind !== 'read' || name === null)
        return asked !== null ? button(changingTo(asked), () => ctx.openSettings('general'), { variant: 'ghost', className: 'model-chip', title: WAITS }) : answered === null ? null : button(answered, () => ctx.openSettings('general'), { variant: 'ghost', className: 'model-chip', title: `The model that answered: ${answered}. Change it in Settings.` });
    const { words, title } = chipSays(state.model, name, answered, asked);
    const choices = chipChoices(ctx, ctx.model, state.model, name);
    const details = menu(asked === null ? `Model: ${words}. Change it.` : words, choices);
    // Named, so it stays open through the redraws of an answer being written.
    details.id = 'model-menu';
    details.classList.add('model-menu');
    const summary = details.querySelector('summary');
    const port = ctx.model;
    // Opened, it reads the model again: it may have been switched elsewhere.
    details.addEventListener('keydown', (event) => {
        if (!details.hasAttribute('open') && ['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key))
            void port.refresh();
    }, true);
    summary?.addEventListener('click', () => {
        if (details.hasAttribute('open'))
            void port.refresh();
    });
    if (summary) {
        summary.setAttribute('aria-haspopup', 'menu');
        summary.id = 'model-menu-trigger';
        summary.className = 'model-chip button ghost';
        summary.setAttribute('data-tooltip', title);
        summary.removeAttribute('title');
        summary.replaceChildren(h('span', { class: 'model-chip-label' }, words), icon('chevron', 12));
    }
    const content = details.querySelector('.menu-popover');
    content?.setAttribute('role', 'menu');
    content?.setAttribute('aria-label', 'Model and thinking');
    const rows = content?.querySelectorAll<HTMLButtonElement>(':scope > button') ?? [];
    let heading = '';
    for (const [index, row] of [...rows].entries()) {
        const choice = choices[index];
        if (!choice)
            continue;
        if (choice.heading !== undefined) {
            heading = `model-menu-heading-${index}`;
            row.before(h('p', { class: 'menu-heading', id: heading }, choice.heading));
        }
        row.setAttribute('role', choice.checked === undefined ? 'menuitem' : 'menuitemradio');
        if (choice.checked !== undefined) {
            row.setAttribute('aria-checked', String(choice.checked));
            row.setAttribute('aria-describedby', heading);
            if (!choice.checked)
                row.querySelector('svg')?.classList.add('unchecked-mark');
        }
    }
    return details;
}
