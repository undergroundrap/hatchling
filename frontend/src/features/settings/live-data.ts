// Commands to copy into a terminal on this machine, as Settings shows them on
// a real install, and setting Hatchling up with them.
import type { AppContext } from '../../app/context.js';
import { h } from '../../components/dom.js';
import { button } from '../../components/ui.js';
import { KEY_COMMANDS, modelCommands, onWindows } from '../../session/data-commands.js';
import type { DataCommand } from '../../session/data-commands.js';
function copyButton(ctx: AppContext, copied: string, said: string, what: string): HTMLElement {
    const copy = (): void => {
        void navigator.clipboard.writeText(copied).then(() => ctx.toast(said), () => ctx.toast(`That couldn’t be copied. Select the ${what} instead.`, true));
    };
    return button('Copy', copy, { variant: 'ghost' });
}
/** Whether the Windows setup made this install. */
export function onWindowsSetup(ctx: AppContext): boolean {
    const setup = ctx.setup?.current();
    return setup?.kind === 'read' && setup.setup.windowsSetup;
}
/** `item` as it's typed on this install. */
function forHere(ctx: AppContext, item: DataCommand): DataCommand {
    return onWindowsSetup(ctx) ? onWindows(item) : item;
}
function commandWell(ctx: AppContext, item: DataCommand): HTMLElement {
    return h('div', { class: 'command-well' }, h('code', {}, item.command), copyButton(ctx, item.command, onWindowsSetup(ctx) ? 'Copied. Open PowerShell from the Start menu, and paste it there.' : 'Copied. Paste it in a terminal on this machine.', 'command'));
}
/** An address to read whole, and to copy. */
export function addressLine(ctx: AppContext, address: string): HTMLElement {
    return h('div', { class: 'command-well' }, h('code', {}, address), copyButton(ctx, address, 'Copied.', 'address'));
}
/** One command to copy, and what it does. */
export function commandRow(ctx: AppContext, given: DataCommand): HTMLElement {
    const item = forHere(ctx, given);
    return h('div', { class: 'data-command' }, h('strong', {}, item.title), h('p', { class: 'data-description' }, item.note), commandWell(ctx, item));
}
/** One command to copy, where what's around it says what it does. */
export function commandLine(ctx: AppContext, given: DataCommand): HTMLElement {
    return commandWell(ctx, forHere(ctx, given));
}
/** Several commands to copy, under one heading. */
export function commandGroup(ctx: AppContext, title: string, items: readonly DataCommand[]): HTMLElement {
    return h('section', {}, h('h3', { class: 'settings-section-title' }, title), h('div', { class: 'settings-group' }, ...items.map((item) => commandRow(ctx, item))));
}
/** Where commands to copy are to be run, and who sees what's typed there. */
function whereToRun(ctx: AppContext): string {
    return `${onWindowsSetup(ctx) ? 'You don’t need these for everyday use. To protect your vault or make a backup, open the Start menu and type its name. If you want one of these, open PowerShell from the Start menu yourself, paste it there and press Enter. You don’t need Linux or sudo.' : 'Run these in a terminal you opened yourself.'} Anything secret you type there goes to Hatchling, and to nothing else.`;
}
/** Setting up a model: the first, or with one in use, more to switch between. `under` says where on this install they're switched. */
export function modelPlace(ctx: AppContext, under: string): HTMLElement[] {
    const models = modelCommands(ctx.model?.current());
    return [h('p', { class: 'settings-note' }, `${whereToRun(ctx)} Set up as many models as you like, and switch between them ${under}.`), commandGroup(ctx, models.title, models.commands)];
}
/** Who can open the vault, and what to do about a key. */
export function vaultCommands(ctx: AppContext): HTMLElement[] {
    return [h('p', { class: 'settings-note' }, whereToRun(ctx)), commandGroup(ctx, 'Who can open your vault', KEY_COMMANDS)];
}
/** A row that opens a place of its own. The keyboard comes back to it by `id`. */
export function placeRow(title: string, said: string, id: string, open: () => void): HTMLElement {
    const control = button('Open', open, { variant: 'ghost', id });
    control.setAttribute('aria-label', `Open ${title}`);
    return h('div', { class: 'data-row' }, h('div', {}, h('strong', {}, title), h('p', { class: 'data-description' }, said)), control);
}
