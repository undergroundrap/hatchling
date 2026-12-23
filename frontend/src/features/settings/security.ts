// The Your security section: docs/your-security.md, said of this install.
import type { AppContext } from '../../app/context.js';
import { h } from '../../components/dom.js';
import { markdown } from '../../components/ui.js';
import type { SetupState } from '../../session/setup.js';
import { placeRow, vaultCommands } from './live-data.js';
import type { SettingsNavigation } from './settings-navigation.js';
import { YOUR_SECURITY } from './your-security-text.js';
/** The place for who can open the vault, which General and Your security both lead to. */
export const VAULT_PLACE = 'vault-keys';
/** How this install's vault opens, in the page's words. Nothing until it's been read: a guess here would be a claim. */
export function onThisInstall(setup: SetupState | undefined): string | null {
    if (setup?.kind !== 'read')
        return null;
    switch (setup.setup.tier) {
        case 'hardware_key':
            return 'On this install, the vault opens with a security key or a backup code.';
        case 'totp':
            return 'On this install, the vault opens with authenticator codes, so a stolen disk still opens it.';
        case 'file':
            return 'On this install, the vault\'s key is in a file on the same disk, so a stolen disk opens it. Protect your vault changes that.';
    }
}
/** What holds the agent's rooms on this install, when it's the weaker way. Nothing otherwise, and nothing until it's been read. */
export function roomsOnThisInstall(setup: SetupState | undefined): string | null {
    if (setup?.kind !== 'read' || !setup.setup.processLimitsOnly)
        return null;
    return 'On this install, the agent\'s rooms are held by process limits alone: this machine gives Hatchling no cgroup to bound a room\'s memory and CPU as a whole, and the agent\'s computer and its browser can\'t run. sudo hatchling-broker doctor says why, and what would change it.';
}
/** Said when this install couldn't be read: the page below is then said of no install in particular. Nothing in the demo, and nothing while it's being read. */
export function unreadOnThisInstall(setup: SetupState | undefined): string | null {
    if (setup?.kind !== 'failed')
        return null;
    return 'Hatchling couldn\'t read how this install is protected, so nothing below is said of it in particular. sudo hatchling-broker doctor says what this install has, and what\'s off.';
}
/** How the vault opens here, in a row's few words. Until it's been read, only what the row leads to. */
function vaultSaid(setup: SetupState | undefined): string {
    if (setup?.kind !== 'read')
        return 'Who can open your vault, and what to do about a lost key.';
    switch (setup.setup.tier) {
        case 'hardware_key':
            return 'A security key or a backup code opens your vault.';
        case 'totp':
            return 'Authenticator codes open your vault, so a stolen disk still opens it.';
        case 'file':
            return 'None protects your vault: its key is on the same disk, so a stolen disk opens it.';
    }
}
/** The row that leads to who can open the vault. */
export function vaultRow(ctx: AppContext, nav: SettingsNavigation): HTMLElement {
    return placeRow('Security keys', vaultSaid(ctx.setup?.current()), 'open-vault-keys', () => nav.open(VAULT_PLACE));
}
const noticed = (said: string | null): HTMLElement[] => said === null ? [] : [h('div', { class: 'notice' }, said)];
/** Who can open the vault: how it stands on this install, and the commands that change it. */
export function vaultPlace(ctx: AppContext): HTMLElement {
    const setup = ctx.setup?.current();
    return h('div', { class: 'settings-stack' }, ...noticed(onThisInstall(setup)), ...vaultCommands(ctx));
}
export function securityTab(ctx: AppContext, nav: SettingsNavigation): HTMLElement {
    if (nav.detail === VAULT_PLACE)
        return vaultPlace(ctx);
    const setup = ctx.setup?.current();
    const keys = ctx.state.mode === 'live' ? h('div', { class: 'settings-group' }, vaultRow(ctx, nav)) : null;
    return h('div', { class: 'settings-stack' }, ...[unreadOnThisInstall(setup), onThisInstall(setup), roomsOnThisInstall(setup)].flatMap(noticed), keys, markdown(YOUR_SECURITY, true, { links: true }));
}
