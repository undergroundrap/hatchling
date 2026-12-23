import { DATA_TITLES, liveDataControls } from './data-controls.js';
import { openAgentControls } from '../../automation/bridge.js';
import { clearDocumentDrafts } from '../library/markdown-editor.js';
import { icon } from '../../components/icons.js';
import { generalTab } from './general.js';
import { generalReads } from './general-standing.js';
import type { AppContext } from '../../app/context.js';
import { h, replacePreservingFocus, scrolledByKeyboard, valueOf } from '../../components/dom.js';
import { button, field, markdown, selectField, textareaField, toggle } from '../../components/ui.js';
import { channelsTab, devicesTab, settingIcons } from './trust-tabs.js';
import { connectorsTab, walletTab } from './connections.js';
import { secureStoreTab } from './credentials.js';
import { securityTab, VAULT_PLACE } from './security.js';
import { permissionsTab } from './permissions.js';
import { skillsTab, watchSkills } from './skills.js';
import type { SettingsNavigation } from './settings-navigation.js';
import type { Unapplied } from './choice.js';
import { forgetUnsent, watchAsked } from './model-asking.js';
import { FrameDraw } from '../../app/frame-draw.js';
import { iconButton } from '../../components/ui.js';
import { openShortcuts, openDownloads, openIssueReport } from '../../app/support.js';
const allSections = [{ id: 'general', title: 'General' }, { id: 'security', title: 'Your security' }, { id: 'connectors', title: 'Connectors' }, { id: 'wallet', title: 'Wallet' }, { id: 'secure', title: 'Secure store' }, { id: 'permissions', title: 'Permissions' }, { id: 'skills', title: 'Skills' }, { id: 'channels', title: 'Messaging channels' }, { id: 'devices', title: 'Devices' }, { id: 'data', title: 'Data controls' }, { id: 'help', title: 'Help & support' }, { id: 'legal', title: 'Legal info' }];
/** What a real install has no use for yet, so it isn't offered. */
const NOT_LIVE = new Set(['secure', 'channels', 'devices']);
export function openSettings(ctx: AppContext, initial = 'general'): void {
    const sections = allSections.filter(section => !(ctx.state.mode === 'live' && NOT_LIVE.has(section.id)));
    let active = sections.some((section) => section.id === initial) ? initial : 'general';
    let detail = '';
    let detailId = '';
    const history: {
        detail: string;
        id: string;
        top: number;
        /** The control that opened it. */
        from: string;
    }[] = [];
    const rootScroll = new Map<string, number>();
    const titles: Record<string, string> = { 'credential-add': 'Secure credentials store', 'websites': ctx.state.mode === 'live' ? 'Websites' : "Websites you've allowed", 'network': 'Direct network protocols', 'signed-in': 'Signed-in sites', 'permission-connectors': 'Connector permissions', 'permission-artifacts': 'Artifact permissions', 'permission-scheduled': 'Scheduled task permissions', 'permission-advanced': 'Advanced approval settings', 'wallet-examples': 'Sample wallets', 'add-model': 'Add a model', 'usage': 'Usage and limits', [VAULT_PLACE]: 'Security keys', ...DATA_TITLES };
    const selectSection = (id: string): void => {
        if (!detail)
            rootScroll.set(active, layout.querySelector('.settings-pane')?.scrollTop ?? 0);
        active = id;
        detail = '';
        detailId = '';
        history.length = 0;
        refresh(rootScroll.get(id) ?? 0);
    };
    const layout = h('div', { class: 'settings-layout' });
    const ref = ctx.dialogs.open('Settings', layout, 'settings-dialog');
    // The skills can arrive after the Skills pane was drawn (#625): draw it
    // again when they change, while the dialog is open.
    // How the lists here were read counts too, and whether there's a connection to read them over.
    const lists = (): readonly unknown[] => [ctx.state.skills, ctx.state.websitePermissions, ctx.state.signedInSites, ctx.keptLists && [ctx.keptLists.listed('skills'), ctx.keptLists.listed('sites'), ctx.keptLists.listed('signed-in')], ctx.attention?.listed?.(), ctx.attention?.isOff?.(), ctx.state.jobs.length, ctx.delivery.connection];
    const stopWatching = watchSkills(ctx.adapter, lists, () => {
        if (!ref.element.isConnected) {
            stopWatching();
            return;
        }
        if (active === 'skills' || (active === 'permissions' && ctx.state.mode === 'live'))
            refresh();
    });
    ref.element.addEventListener('close', stopWatching);
    // What General and Your security show is drawn again as it changes, so that
    // neither goes on saying what's no longer so. What the owner chose or is
    // writing there is kept in `unapplied`. It waits for the end of a press,
    // and for an open list to close.
    const unapplied: Unapplied = new Map();
    const isListOpen = (): boolean => CSS.supports('selector(:open)') && layout.querySelector('.settings-pane select:open') !== null;
    const drawing = new FrameDraw(() => {
        if (!ref.element.isConnected || (active !== 'general' && active !== 'security'))
            return;
        if (isListOpen())
            drawing.soon();
        else
            refresh();
    }, window);
    // For a second at most: a browser's own list can take the release.
    let pressTimer = 0;
    layout.addEventListener('pointerdown', () => {
        drawing.hold();
        window.clearTimeout(pressTimer);
        pressTimer = window.setTimeout(drawing.release, 1000);
    });
    window.addEventListener('pointerup', drawing.release);
    window.addEventListener('pointercancel', drawing.release);
    const stopReads = watchSkills(ctx.adapter, () => generalReads(ctx), () => {
        if (!ref.element.isConnected)
            stopReads();
        else if (ctx.state.mode === 'live')
            drawing.soon();
    });
    // A choice of a model shows on its buttons while it's on its way, wherever it was made.
    const stopAsked = watchAsked(drawing.soon);
    ref.element.addEventListener('close', () => {
        stopReads();
        stopAsked();
        forgetUnsent(ctx.model);
        window.clearTimeout(pressTimer);
        drawing.cancel();
        window.removeEventListener('pointerup', drawing.release);
        window.removeEventListener('pointercancel', drawing.release);
    });
    const refresh = (top?: number): void => {
        const scroll = top ?? layout.querySelector('.settings-pane')?.scrollTop ?? 0;
        drawing.cancel();
        // Where Settings is now, for what comes back after it has moved on.
        const nested: SettingsNavigation = {
            get detail() { return detail; },
            get id() { return detailId; },
            unapplied,
            refresh: () => refresh(),
            open: (next, id = '') => {
                history.push({ detail, id: detailId, top: layout.querySelector('.settings-pane')?.scrollTop ?? 0, from: document.activeElement?.id ?? '' });
                detail = next;
                detailId = id;
                refresh(0);
                if (!layout.contains(document.activeElement))
                    layout.querySelector<HTMLElement>('.settings-pane h2')?.focus({ preventScroll: true });
            },
            back: () => {
                const previous = history.pop();
                detail = previous?.detail ?? '';
                detailId = previous?.id ?? '';
                refresh(previous?.top ?? 0);
                requestAnimationFrame(() => {
                    const from = previous?.from ? document.getElementById(previous.from) : null;
                    (from !== null && layout.contains(from) ? from : layout.querySelector<HTMLElement>('.settings-pane h2'))?.focus({ preventScroll: true });
                });
            },
        };
        const nav = h('nav', { class: 'settings-nav', 'aria-label': 'Settings sections' }, h('h2', { class: 'settings-nav-title' }, 'Settings'), ...sections.map((section) => {
            const node = button(section.title, () => selectSection(section.id), { icon: settingIcons[section.id] ?? 'settings', variant: 'ghost', className: active === section.id ? 'active' : '' });
            if (active === section.id)
                node.setAttribute('aria-current', 'page');
            return node;
        }));
        const mobileSections = selectField('Settings section', 'settings-section', [...sections.map((section) => ({ value: section.id, label: section.title })), ...(ctx.state.mode === 'live' ? [] : [{ value: 'reset', label: 'Reset local demo…' }])], active);
        mobileSections.classList.add('settings-nav-mobile');
        mobileSections.querySelector('select')?.addEventListener('change', (event) => {
            const target = event.currentTarget;
            if (!(target instanceof HTMLSelectElement))
                return;
            if (target.value === 'reset') {
                target.value = active;
                resetDemo(ctx);
                return;
            }
            if (sections.some((section) => section.id === target.value)) {
                selectSection(target.value);
            }
        });
        nav.append(mobileSections);
        // Connected to Hatchling there's no account to leave: the app's key
        // lives only in this tab, and closing it is leaving.
        if (ctx.state.mode !== 'live')
            nav.append(h('div', { class: 'settings-nav-bottom' }, button('Log out', () => {
                ctx.dialogs.confirm('Leave this local workspace?', 'There is no signed-in account in this frontend. Close the workspace without deleting your local edits? Reset is available in Data controls.', () => {
                    ctx.dialogs.closeAll();
                    const welcome = h('div', { class: 'stack' }, h('p', {}, 'The local workspace is paused. Your saved edits are still on this device.'));
                    const paused = ctx.dialogs.open('Workspace paused', welcome);
                    welcome.append(button('Return to workspace', paused.close, { variant: 'primary' }));
                }, { label: 'Leave workspace' });
            }, { icon: 'logout', variant: 'ghost' })));
        const title = detail === 'skill' ? ctx.state.skills.find(item => item.name === detailId)?.name ?? 'Skill' : detail === 'connector' ? ctx.state.connectors.find(item => item.id === detailId)?.name ?? 'Connector' : detail === 'wallet-provider' ? ctx.state.providers.find(item => item.id === detailId)?.name ?? 'Payment methods' : titles[detail] ?? (active === 'secure' ? 'Secure credentials store' : sections.find(section => section.id === active)?.title ?? 'General');
        const pane = h('section', { class: 'settings-pane', id: 'settings-pane', tabindex: -1, 'data-scroll': 'settings-pane', 'data-section': active, 'data-detail': detail }, h('div', { class: `settings-pane-heading ${detail ? 'is-nested' : ''}` }, detail ? iconButton('chevron', 'Back in settings', nested.back, 'settings-back') : null, h('h2', { tabindex: -1 }, title)));
        switch (active) {
            case 'connectors':
                pane.append(connectorsTab(ctx, nested));
                break;
            case 'wallet':
                pane.append(walletTab(ctx, nested));
                break;
            case 'secure':
                pane.append(secureStoreTab(ctx, nested));
                break;
            case 'permissions':
                pane.append(permissionsTab(ctx, nested));
                break;
            case 'skills':
                pane.append(skillsTab(ctx, nested));
                break;
            case 'channels':
                pane.append(channelsTab(ctx, () => refresh()));
                break;
            case 'devices':
                pane.append(devicesTab(ctx, () => refresh()));
                break;
            case 'data':
                pane.append(ctx.state.mode === 'live' ? liveDataControls(ctx, nested) : dataTab(ctx, () => refresh()));
                break;
            case 'security':
                pane.append(securityTab(ctx, nested));
                break;
            case 'help':
                pane.append(ctx.state.mode === 'live' ? liveHelpTab(ctx) : helpTab(ctx));
                break;
            case 'legal':
                pane.append(ctx.state.mode === 'live' ? liveLegalTab() : legalTab());
                break;
            default: pane.append(generalTab(ctx, nested));
        }
        if (scrolledByKeyboard(pane))
            pane.setAttribute('aria-label', title);
        // What goes as it's used hands the keyboard on to this page: the one behind the dialog is out of reach.
        pane.querySelectorAll<HTMLElement>('[data-focus-next="main"]').forEach(control => { control.dataset['focusNext'] = 'settings-pane'; });
        // What was opened to read stays open.
        const opened = [...layout.querySelectorAll('.settings-pane details[id][open]')].map(more => more.id);
        pane.querySelectorAll('details').forEach(more => { more.open ||= opened.includes(more.id); });
        // So does one that's no longer there as its own place is drawn again: to its section's heading, else to this page.
        const held = document.activeElement;
        const before = layout.querySelector<HTMLElement>('.settings-pane');
        if (held instanceof HTMLElement && before?.contains(held) && before.dataset['section'] === active && before.dataset['detail'] === detail)
            held.dataset['focusNext'] ??= `${held.closest('.general-section')?.querySelector('h3[id]')?.id ?? ''} settings-pane`.trim();
        replacePreservingFocus(layout, nav, pane);
        pane.scrollTop = scroll;
    };
    refresh();
    // Whether memory is automatic is read as Settings opens (WO-057), and
    // General drawn again once it's said.
    void ctx.memoryDetails?.opened().then(drawing.soon);
    ref.element.addEventListener('keydown', (event) => {
        if (event.key === 'Escape' && !detail) {
            event.preventDefault();
            event.stopPropagation();
            ref.close();
        }
    });
}
function resetDemo(ctx: AppContext): void { ctx.dialogs.confirm('Reset this local workspace?', 'This removes all demo edits, imported attachments, and local approval history from this browser, then restores the original fixtures. Export anything you need first.', () => { void ctx.run({ type: 'demo.reset' }).then(() => { ctx.dialogs.closeAll(); ctx.navigate('chat'); ctx.dock.close(); ctx.dialogs.closeAll(); clearDocumentDrafts(ctx); }); }, { label: 'Reset demo', danger: true }); }
function dataTab(ctx: AppContext, refresh: () => void): HTMLElement {
    const privacy = h('div', { class: 'settings-group privacy-card' }, icon('shield', 21), h('div', {}, h('strong', {}, 'Your privacy is important to us'), h('p', {}, 'Learn about the steps we take to keep your information private and secure.'), button('Learn more', () => {
        ctx.dialogs.open('Privacy in this local demo', h('div', { class: 'stack' }, h('p', {}, 'This frontend stores its scripted event log in your browser. No account, telemetry service, or model training endpoint is connected.'), h('p', {}, 'Import only non-sensitive memory notes. Export downloads local workspace data. Reset removes local edits and restores the examples; it does not contact or delete data from any external account.')));
    }, { variant: 'link' })));
    const importMemory = (): void => {
        const file = h('input', { type: 'file', accept: '.md,.txt,text/plain,text/markdown', 'aria-label': 'Choose memory file' });
        const form = h('form', { class: 'stack' }, h('p', { class: 'muted text-small' }, 'Review a plain-text or Markdown note before adding it to local memory. Do not include passwords, codes, tokens, or payment details.'), file, field('Title', 'title', '', { required: true }), textareaField('Memory to import', 'body', '', 8), h('button', { type: 'submit', class: 'button primary' }, 'Import note'));
        const ref = ctx.dialogs.open('Import memory', form, 'memory-import-dialog');
        file.addEventListener('change', () => {
            const selected = file.files?.[0];
            if (!selected)
                return;
            if (selected.size > 100000) {
                ctx.toast('Choose a text note smaller than 100 KB.', true);
                file.value = '';
                return;
            }
            void selected.text().then((text) => {
                const title = form.querySelector<HTMLInputElement>('[name="title"]');
                const body = form.querySelector<HTMLTextAreaElement>('[name="body"]');
                if (title)
                    title.value = selected.name.replace(/\.(md|txt)$/iu, '');
                if (body)
                    body.value = text;
            }).catch(() => ctx.toast('That file could not be read. Paste the note instead.', true));
        });
        form.addEventListener('submit', (event) => {
            event.preventDefault();
            void ctx.run({ type: 'memory.save', id: '', title: valueOf(form, 'title'), body: valueOf(form, 'body') }).then((result) => {
                if (result.ok)
                    ref.close();
            });
        });
    };
    const row = (title: string, action: () => void): HTMLElement => {
        const control = button(title, action, { variant: 'ghost', className: 'data-navigation-row' });
        control.append(icon('chevron', 16));
        return control;
    };
    return h('div', { class: 'settings-stack data-controls-stack' }, privacy, h('section', {}, h('div', { class: 'settings-group data-toggle-card' }, toggle('Help improve our AI models', ctx.state.settings.telemetry, (value) => { void ctx.run({ type: 'settings.telemetry', value }).then(refresh); })), h('p', { class: 'data-description' }, 'Preference preview only. This frontend does not send interactions or train models.')), h('div', { class: 'settings-group data-links-card' }, row('Import memory', importMemory), row('Download your agent data', () => { void ctx.run({ type: 'data.export' }); })), h('section', {}, h('div', { class: 'settings-group data-reset-card' }, button('Reset hatchling', () => resetDemo(ctx), { variant: 'danger' })), h('p', { class: 'data-description' }, 'Removes local demo edits, chat history and saved tasks, then restores the original examples.')), h('details', { class: 'data-advanced' }, h('summary', {}, 'More data options'), row('Memory & preferences', () => { ctx.dialogs.closeAll(); ctx.navigate('memory'); }), row('Recover deleted artifacts', () => { ctx.dialogs.closeAll(); ctx.navigate('library', 'trash'); })));
}
function liveHelpTab(ctx: AppContext): HTMLElement {
    const setup = ctx.setup?.current();
    const windows = setup?.kind === 'read' && setup.setup.windowsSetup;
    return h('div', { class: 'settings-stack' }, h('div', { class: 'settings-group support-links' }, button('Keyboard shortcuts', () => openShortcuts(ctx), { icon: 'keyboard', variant: 'ghost' }), button('New versions', () => openDownloads(ctx), { icon: 'download', variant: 'ghost' }), button('Report an issue', () => openIssueReport(ctx), { icon: 'bug', variant: 'ghost' })), h('div', { class: 'settings-group support-links' }, ...(['browser', 'memory', 'schedule'] as const).map(route => button(route === 'schedule' ? 'Scheduled work' : route[0]?.toUpperCase() + route.slice(1), () => { ctx.dialogs.closeAll(); ctx.navigate(route); }, { variant: 'ghost' }))), markdown(`## Keyboard\n\n- Control or Command + K opens Search.\n- Alt + 1 through 7 switches the main areas.\n- Enter sends a chat message; Shift + Enter adds a line.\n- Escape closes a window or open menu.\n\n## More help\n\n${windows ? '[Hatchling on Windows](https://github.com/undergroundrap/hatchling/blob/main/docs/windows.md) explains what the setup added. ' : ''}[The documentation](https://github.com/undergroundrap/hatchling/tree/main/docs) covers the rest.`, true, { links: true }));
}
function helpTab(ctx: AppContext): HTMLElement {
    return h('div', { class: 'settings-stack' }, h('div', { class: 'settings-group support-links' }, button('Keyboard shortcuts', () => openShortcuts(ctx), { icon: 'keyboard', variant: 'ghost' }), button('Download apps', () => openDownloads(ctx), { icon: 'download', variant: 'ghost' }), button('Report an issue', () => openIssueReport(ctx), { icon: 'bug', variant: 'ghost' })), h('div', { class: 'settings-group support-links' }, ...(['browser', 'memory', 'schedule', 'notifications'] as const).map(route => button(route === 'schedule' ? 'Scheduled work' : route[0]?.toUpperCase() + route.slice(1), () => { ctx.dialogs.closeAll(); ctx.navigate(route); }, { variant: 'ghost' }))), markdown('## A small guide\n\nUse the left rail to move between Chat, Feed, Ideas, Goals, and Library. Help & support links to Browser, Memory, Scheduled work, and Notifications.\n\nUse Control/Command + Shift + D, or Open demo scenarios below, to try every acceptance scenario. Nothing leaves your browser.\n\n## Keyboard\n\n- Control or Command + K opens Search.\n- Alt + 1 through 7 switches the main areas.\n- Enter sends a chat message; Shift + Enter adds a line.\n- Escape closes a modal or open menu.\n- Tab reaches every control, including card menus.\n\n## Iterating the code\n\nThe source includes AGENTS.md, an adapter contract, deterministic fixtures, an AST linter, strict compiler checks, unit tests, and browser tests. Feature modules do not import the scripted adapter.'), button('Open demo scenarios', () => { ctx.dialogs.closeAll(); ctx.openScenarios(); }, { icon: 'play', variant: 'primary' }), button('Agent control', () => openAgentControls(ctx), { icon: 'code' }), button('Export a reproducible state', () => { void ctx.run({ type: 'data.export' }); }, { icon: 'download' }));
}
function liveLegalTab(): HTMLElement {
    return h('div', { class: 'settings-stack' }, markdown('## Hatchling\n\nMade by Ocean Bennett. Copyright (c) 2026 Ocean Bennett.\n\nHatchling is free software, under the [GNU Affero General Public License](https://github.com/undergroundrap/hatchling/blob/main/LICENSE), version 3 or later, with [three short additional terms](https://github.com/undergroundrap/hatchling/blob/main/NOTICE.md). It comes with no warranty.\n\nThe [source code](https://github.com/undergroundrap/hatchling) is yours to read, change and share.\n\n## Building on it\n\nA work built on Hatchling keeps the credit “Built on Hatchling by Ocean Bennett”, and a changed version has to say it’s changed.', true, { links: true }));
}
function legalTab(): HTMLElement { return h('div', { class: 'settings-stack' }, h('div', { class: 'notice' }, icon('file', 21), 'Frontend demonstration, not a hosted service'), markdown('## About this build\n\nThis implementation recreates the supplied layout direction with original sample content and the user-supplied chick avatar. Hatchling is the product name. Reference images inform interaction patterns only; sample content is synthetic.\n\n## Local data\n\nChanges are retained in this browser’s storage. Import only non-sensitive files. Shared snapshots are local previews, not externally hosted publications. Clearing browser data removes this workspace.\n\n## No real external actions\n\nPurchases, account connections, browser automation, device pairing, voice calls, and scheduled workers are simulations. The UI does not charge a card, send a message, or connect a real account.\n\n## Source and assets\n\nSource is supplied for iteration. Reference artwork remains subject to its original owner’s rights. The small demo audio, video, PDF and hand-authored interface icons are included as sample assets. No bundled system fonts are distributed.')); }
