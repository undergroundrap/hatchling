import { chatGroups, connectorChats } from '../features/chat/connector-chats.js';
import { sideChatDisclosure, relativeChatTime, navigationResizer, setChatNavigationOpen } from '../features/chat/chat-navigation.js';
import { openShortcuts, openDownloads, openIssueReport } from './support.js';
import type { AppContext, LibraryFilter, Route } from './context.js';
import type { IconName } from '../protocol/models.js';
import type { SideChatsPort } from '../session/side-chats.js';
import { h, valueOf } from '../components/dom.js';
import { bindIconMotion } from '../components/motion.js';
import { icon } from '../components/icons.js';
import { unlessPressed } from '../components/press.js';
import { workingMark } from '../components/working-mark.js';
import { libraryNames, libraryView, offersView } from '../features/library/library.js';
import { button, field, iconButton, menu } from '../components/ui.js';
import { chatMemory, openChat, separateMark, sharingChoice, sharingOf } from '../features/chat/chat-memory.js';
import { chatTurn, deletedSchedules, deletedWords, missedRun, offersSideChats, sideChatsNote, waitsFor } from '../features/chat/side-chats.js';
import { needsNotRead, needsYou } from '../features/notifications/needs.js';
export const primaryAreas: readonly {
    route: Route;
    name: string;
    icon: IconName;
}[] = [{ route: 'chat', name: 'Chat', icon: 'chat' }, { route: 'search', name: 'Search', icon: 'search' }, { route: 'feed', name: 'Feed', icon: 'feed' }, { route: 'ideas', name: 'Ideas', icon: 'idea' }, { route: 'goals', name: 'Goals', icon: 'goal' }, { route: 'memory', name: 'Memory', icon: 'memory' }, { route: 'library', name: 'Library', icon: 'library' }];
/** The way to Notifications, connected to Hatchling: with how many things need the owner, as the page lists them, or a dot when only something new happened, and a mark of its own when there may be more than Hatchling could read. */
function notificationsButton(ctx: AppContext): HTMLElement {
    const isHere = ctx.ui.route === 'notifications';
    const node = iconButton('bell', 'Notifications', () => ctx.navigate('notifications'), isHere ? 'active' : '');
    node.id = 'rail-notifications';
    if (isHere)
        node.setAttribute('aria-current', 'page');
    const waiting = needsYou(ctx).length;
    const isNew = !isHere && ctx.happenings?.waiting() === true;
    if (waiting)
        node.append(h('span', { class: 'rail-count', 'aria-hidden': true }, waiting > 99 ? '99+' : String(waiting)));
    else if (isNew)
        node.append(h('span', { class: 'rail-unread', 'aria-hidden': true }));
    const isUnsure = needsNotRead(ctx).missing.length > 0;
    if (isUnsure)
        node.append(h('span', { class: 'rail-unsure', 'aria-hidden': true }, icon('warning', 14)));
    const said = [waiting === 0 ? null : waiting === 1 ? '1 thing needs you.' : `${waiting} things need you.`, isUnsure ? 'Hatchling couldn’t read everything that may need you.' : null, isNew ? 'Something new happened.' : null].filter(words => words !== null);
    if (said.length)
        node.setAttribute('aria-description', said.join(' '));
    return node;
}
export function renderRail(ctx: AppContext): HTMLElement {
    const nav = h('nav', { class: 'icon-rail', 'aria-label': 'Product areas' }, h('div', { class: 'rail-primary', 'data-scroll': 'rail' }, ...primaryAreas.map((area) => {
        const node = iconButton(area.icon, area.name, () => area.route === 'search' ? ctx.openSearch() : ctx.navigate(area.route, area.route === 'chat' ? ctx.ui.chatId : undefined), ctx.ui.route === area.route ? 'active' : '');
        node.id = `rail-${area.route}`;
        if (area.route === 'chat')
            node.addEventListener('pointerenter', () => {
                if (ctx.ui.route === 'chat' && !ctx.state.settings.keepChatPanelVisible && !ctx.ui.navOpen && window.innerWidth > 800) {
                    ctx.ui.navOpen = true;
                    ctx.render();
                }
            });
        bindIconMotion(node, ctx.ui.route === area.route && ctx.ui.lastMotionRoute !== ctx.ui.route);
        if (area.route === 'chat' && ctx.state.chats.some((chat) => chat.unread && !chat.archived))
            node.append(h('span', { class: 'rail-unread', role: 'img', 'aria-label': 'Unread conversations' }));
        if (ctx.ui.route === area.route)
            node.setAttribute('aria-current', 'page');
        return node;
    })));
    if (ctx.ui.route !== 'chat' || ctx.dock.keepsRail) {
        const brand = h('button', { class: 'rail-avatar', 'aria-label': ctx.state.mode === 'scripted' ? 'hatchling · scripted workspace' : 'hatchling workspace', 'data-tooltip': ctx.state.mode === 'scripted' ? 'hatchling · scripted workspace' : 'hatchling workspace', type: 'button' }, h('img', { src: ctx.state.settings.avatar || './media/rail-avatar.png', alt: '' }));
        brand.addEventListener('click', () => ctx.openSettings('general'));
        nav.prepend(brand);
    }
    const more = menu('More', [
        { label: 'Keyboard shortcuts', icon: 'keyboard', action: () => openShortcuts(ctx) },
        { label: ctx.state.mode === 'live' ? 'New versions' : 'Download apps', icon: 'download', action: () => openDownloads(ctx) },
        { label: 'Report an issue', icon: 'bug', action: () => openIssueReport(ctx) },
        { label: 'Settings', icon: 'settings', separatorBefore: true, action: () => ctx.openSettings() },
    ]);
    more.classList.add('rail-more');
    const summary = more.querySelector('summary');
    summary?.replaceChildren(icon('menu', 24));
    summary?.setAttribute('id', 'rail-more');
    summary?.setAttribute('data-tooltip', 'More');
    const actions = more.querySelectorAll('.menu-popover > button');
    actions[0]?.append(h('kbd', {}, 'Ctrl+/'));
    actions[0]?.setAttribute('aria-label', 'Keyboard shortcuts');
    actions[0]?.setAttribute('aria-keyshortcuts', 'Control+/');
    actions[3]?.append(h('kbd', {}, 'Ctrl+,'));
    actions[3]?.setAttribute('aria-label', 'Settings');
    actions[3]?.setAttribute('aria-keyshortcuts', 'Control+,');
    nav.append(h('div', { class: 'rail-bottom' }, ctx.state.mode === 'live' ? notificationsButton(ctx) : iconButton('download', 'Downloads', () => ctx.navigate('library', 'documents')), more));
    ctx.ui.lastMotionRoute = ctx.ui.route;
    return nav;
}
export function renderSidebar(ctx: AppContext): HTMLElement {
    const sidebar = h('aside', { id: 'chat-navigation', class: `navigation-panel ${ctx.ui.navOpen ? 'open' : ''}`, 'aria-label': ctx.ui.route === 'library' ? 'Library navigation' : 'Chat navigation' });
    if (ctx.ui.route === 'library') {
        const search = h('input', { type: 'search', id: 'library-search', class: 'library-search-input', placeholder: 'Search', value: ctx.ui.navSearch, 'aria-label': 'Search library' });
        search.addEventListener('input', () => { ctx.ui.navSearch = search.value; ctx.render(); });
        sidebar.append(h('label', { class: 'library-search' }, icon('search', 16), search));
        const groups: readonly {
            title: string;
            items: readonly {
                id: LibraryFilter;
                name: string;
                icon: IconName;
            }[];
        }[] = [
            { title: 'Artifacts', items: [{ id: 'all', name: 'All artifacts', icon: 'library' }, { id: 'documents', name: 'Documents', icon: 'file' }, { id: 'web', name: 'Web artifacts', icon: 'globe' }] },
            { title: 'Media', items: [{ id: 'images', name: 'Images', icon: 'image' }, { id: 'videos', name: 'Videos', icon: 'video' }, { id: 'audio', name: 'Podcasts', icon: 'audio' }] },
            { title: 'From you', items: [{ id: 'inbox', name: libraryNames.inbox, icon: 'paperclip' }] },
        ];
        const live = ctx.state.mode === 'live';
        const filter = libraryView(ctx);
        for (const group of groups.map(each => ({ title: each.title, items: each.items.filter(item => offersView(ctx, item.id)) })).filter(each => each.items.length > 0))
            sidebar.append(h('div', { class: 'sidebar-group' }, h('h2', {}, group.title), ...group.items.map((item) => button(item.name, () => ctx.navigate('library', item.id), { icon: item.icon, variant: 'ghost', className: `nav-item ${filter === item.id ? 'active' : ''}` }))));
        const files = button('System files', () => ctx.navigate('library', 'system'), { icon: 'folder', variant: 'ghost', className: `nav-item system-nav ${ctx.ui.libraryFilter === 'system' ? 'active' : ''}` });
        sidebar.append(h('div', { class: 'library-nav-bottom' }, live ? null : files, menu('Library options', [...(live ? [] : [{ label: 'Trash', icon: 'trash' as const, action: () => ctx.navigate('library', 'trash') }]), { label: 'Hide navigation', icon: 'panel', action: () => { ctx.ui.navOpen = false; ctx.render(); } }])));
    }
    else {
        const search = h('button', { id: 'chat-search', class: 'nav-search-trigger', type: 'button', 'aria-label': 'Search chats', 'aria-keyshortcuts': 'Control+k Meta+k' }, icon('search', 16), h('span', {}, 'Search'));
        search.addEventListener('click', ctx.openSearch);
        const options = sideChatOptions(ctx);
        sidebar.append(h('div', { class: 'nav-search-row' }, search, options), button('Main chat', () => ctx.navigate('chat', 'main'), { variant: 'ghost', className: `nav-item main-chat-link ${ctx.ui.chatId === 'main' ? 'active' : ''}` }), h('div', { class: 'side-chat-heading' }, sideChatDisclosure(ctx), offersSideChats(ctx).canOpen ? iconButton('plus', 'New side chat', () => { ctx.ui.sideChatsOpen = true; chatForm(ctx); }) : null));
        const chats = chatGroups(ctx.state.chats, ctx.ui.showArchived).side.filter(chat => chat.title.toLowerCase().includes(ctx.ui.navSearch.toLowerCase()));
        const list = h('div', { class: 'side-chat-list', 'data-scroll': 'side-chats' });
        for (const chat of chats) {
            const isAsked = ctx.sideChats !== undefined && isAbout === chat.id;
            const entry = button(chat.title, () => ctx.navigate('chat', chat.id), { variant: 'ghost', className: 'chat-nav-title' });
            if (chat.id === ctx.ui.chatId)
                entry.setAttribute('aria-current', 'page');
            const unsent = ctx.delivery.count(chat.id);
            const mark = chatMark(ctx, chat.id, chat.unread, entry);
            if (unsent)
                entry.append(h('span', { class: `chat-outbox-count${ctx.delivery.attention(chat.id) ? ' needs-attention' : ''}`, role: 'img', 'aria-label': `${unsent} unsent messages` }, icon(ctx.delivery.attention(chat.id) ? 'warning' : 'clock', 12), String(unsent)));
            entry.title = chat.title;
            entry.id = `chat-link-${encodeURIComponent(chat.id)}`;
            const updated = relativeChatTime(chat.updatedAt, ctx.state.clock);
            const recency = h('time', { class: 'chat-recency', datetime: chat.updatedAt ?? '', 'aria-label': updated ? `Last active ${updated} ago` : 'No recorded time' }, updated);
            list.append(h('div', { class: `chat-nav-row ${chat.id === ctx.ui.chatId ? 'active' : ''}`, 'data-motion': ctx.sideChats === undefined ? undefined : `chat-${chat.id}` }, chat.pinned ? icon('pin', 12) : null, entry, separateMark(ctx, chat), recency, mark,
            // A real install doesn't pin or archive one yet (#611).
            ctx.state.mode === 'live' ? menu(`Manage chat ${chat.title}`, [{ label: 'Rename chat', icon: 'edit', action: () => chatForm(ctx, chat.id) }, { label: 'Memory', icon: 'memory', action: () => chatMemory(ctx, chat) }, { label: 'Delete chat', icon: 'trash', danger: true, separatorBefore: true, action: () => {
                        if (ctx.sideChats)
                            void askToDelete(ctx, ctx.sideChats, chat);
                    } }], `chat-menu-${encodeURIComponent(chat.id)}`, isAsked) : menu(`Manage chat ${chat.title}`, [{ label: 'Rename chat', icon: 'edit', action: () => chatForm(ctx, chat.id) }, { label: chat.pinned ? 'Unpin' : 'Pin', icon: 'pin', action: () => { void ctx.run({ type: 'chat.toggle-pin', id: chat.id }, true); } }, { label: chat.archived ? 'Restore chat' : 'Archive chat', icon: 'folder', action: () => { void ctx.run({ type: 'chat.archive', id: chat.id }); } }, { label: 'Delete chat', icon: 'trash', danger: true, separatorBefore: true, disabled: chat.channelId !== null || unsent > 0 || ctx.approvals.pending(chat.id).length > 0 || ctx.ui.preparingChats.has(chat.id) || [...ctx.ui.fileImports.values()].some(item => item.chatId === chat.id), action: () => ctx.dialogs.confirm('Delete this side chat?', 'The transcript and any draft in this chat are removed from this demo. Connector conversations are retained separately.', () => {
                        void ctx.run({ type: 'chat.delete', id: chat.id }).then(result => {
                            if (result.ok && ctx.ui.chatId === chat.id)
                                ctx.navigate('chat', 'main');
                        });
                    }, { label: 'Delete chat', danger: true }) }], `chat-menu-${encodeURIComponent(chat.id)}`)));
        }
        const accordion = h('div', { id: 'side-chat-accordion', class: `side-chat-accordion ${ctx.ui.sideChatsOpen ? '' : 'is-collapsed'}` }, h('div', { class: 'side-chat-accordion-inner' }, list));
        accordion.inert = !ctx.ui.sideChatsOpen;
        if (ctx.sideChats !== undefined) {
            const note = sideChatsNote(ctx, chats.length > 0);
            if (note)
                list.prepend(note);
            sidebar.append(deleteSaid());
        }
        else if (!chats.length)
            list.append(h('p', { class: 'sidebar-empty' }, ctx.ui.showArchived ? 'No archived side chats.' : 'Start a side chat to keep a topic separate.'));
        // A real install has no connected apps yet.
        if (!offersSideChats(ctx).isShown && !chats.length)
            sidebar.querySelector('.side-chat-heading')?.remove();
        else
            sidebar.append(accordion, ...(ctx.state.mode === 'live' ? [] : [connectorChats(ctx)]));
    }
    if (ctx.ui.route === 'chat') {
        const main = sidebar.querySelector('.main-chat-link');
        if (main) {
            main.id = 'chat-link-main';
            main.setAttribute('aria-current', ctx.ui.chatId === 'main' ? 'page' : 'false');
        }
        const mainPending = ctx.delivery.count('main');
        if (mainPending)
            main?.append(h('span', { class: `chat-outbox-count${ctx.delivery.attention('main') ? ' needs-attention' : ''}`, role: 'img', 'aria-label': `${mainPending} unsent messages` }, icon(ctx.delivery.attention('main') ? 'warning' : 'clock', 12), String(mainPending)));
        const mark = main && chatMark(ctx, 'main', ctx.state.chats.find((chat) => chat.id === 'main')?.unread === true, main);
        if (mark)
            main.append(mark);
        sidebar.addEventListener('pointerleave', () => {
            if (window.innerWidth > 800 && !ctx.state.settings.keepChatPanelVisible && !sidebar.contains(document.activeElement) && !sidebar.querySelector('details[open]')) {
                setChatNavigationOpen(ctx, false);
            }
        });
    }
    if (ctx.ui.route === 'chat')
        sidebar.append(navigationResizer(ctx));
    return sidebar;
}
/** What a chat other than the open one can be at, in words. */
const AT = { asking: 'Waiting for your answer', working: 'Hatchling is working', waiting: 'Waiting its turn' } as const;
/** What a chat other than the open one is at, in the list: it waits for the owner, the agent works in it, or its message waits for another chat's run. */
function chatIsAt(ctx: AppContext, chatId: string): keyof typeof AT | null {
    if (ctx.sideChats === undefined || chatId === ctx.ui.chatId)
        return null;
    if (ctx.approvals.pending(chatId).length > 0)
        return 'asking';
    if (chatTurn(ctx, chatId) !== 'working' || missedRun(ctx, chatId) !== null)
        return null;
    return waitsFor(ctx, chatId) === null ? 'working' : 'waiting';
}
/** The mark of a chat in the list, if it has one. `entry`, its button, keeps the chat's name: what the mark says is heard after it. */
function chatMark(ctx: AppContext, chatId: string, isUnread: boolean, entry: Element): HTMLElement | null {
    const at = chatIsAt(ctx, chatId);
    const said = [at === null ? '' : `${AT[at]}.`, isUnread ? 'Unread.' : ''].filter(words => words !== '');
    if (said.length === 0)
        return null;
    entry.setAttribute('aria-description', said.join(' '));
    return h('span', { class: `chat-mark is-${at ?? 'new'}`, 'aria-hidden': true }, at === null ? null : at === 'working' ? workingMark() : icon(at === 'asking' ? 'shield' : 'clock', 14), isUnread ? h('span', { class: 'unread-dot' }) : null);
}
/** How long a delete waits, in milliseconds, for which schedules answer in the chat now. After that it's asked by what's known. */
const SCHEDULES_WAIT = 1500;
/** How long, in milliseconds, that takes before it's said to who hears the page. */
const SAID_AFTER = 100;
/** The side chat whose delete is about to be asked about. Its row shows that. */
let isAbout: string | null = null;
/** That it is, for who hears the page. It's drawn anew each time, and a region that comes with its words isn't read out. */
let heard: HTMLElement | undefined;
function deleteSaid(): HTMLElement {
    heard ??= h('p', { class: 'sr-only', role: 'status', 'aria-live': 'polite' });
    return heard;
}
/** Whether the owner, who was at `from`, went on to something else: another page or chat, a dialog, a menu, or a box they write in. */
function hasGoneOn(ctx: AppContext, from: string): boolean {
    return from !== whereIsOwner(ctx) || document.querySelector('dialog:modal, details.menu[open]') !== null || document.activeElement?.matches('input, textarea, select, [contenteditable]') === true;
}
function whereIsOwner(ctx: AppContext): string {
    return `${ctx.ui.route} ${ctx.ui.chatId}`;
}
/** Asks before deleting a side chat, connected to Hatchling, saying what goes and what stays. Which schedules answer in it is read first, and nothing is asked once the owner went on to something else. */
async function askToDelete(ctx: AppContext, chats: SideChatsPort, { id, title }: {
    readonly id: string;
    readonly title: string;
}): Promise<void> {
    if (isAbout === id)
        return;
    isAbout = id;
    const from = whereIsOwner(ctx);
    ctx.render();
    const saying = setTimeout(() => { deleteSaid().textContent = `Looking up which schedules answer in “${title}”.`; }, SAID_AFTER);
    await Promise.race([chats.refresh(), new Promise(resolve => setTimeout(resolve, SCHEDULES_WAIT))]);
    // Nothing the owner holds down by now goes from under their hand.
    await new Promise<void>(resolve => unlessPressed(resolve));
    clearTimeout(saying);
    if (isAbout !== id)
        return;
    isAbout = null;
    deleteSaid().textContent = '';
    ctx.render();
    // It went meanwhile, on another device, and the owner is told that.
    if (!chats.mayHave(id) || hasGoneOn(ctx, from))
        return;
    const its = chats.schedules(id);
    let cancels = true;
    const schedules = deletedSchedules(its, isOn => { cancels = isOn; });
    const hasDraft = ctx.delivery.savedDrafts().some(draft => draft.chatId === id && draft.text.trim() !== '');
    ctx.dialogs.confirm(`Delete “${title}”?`, 'This can’t be undone.', () => {
        void chats.remove(id, cancels && its !== null ? its.map(schedule => schedule.id) : []).then(result => {
            ctx.toast(result.message, !result.ok);
            if (!result.ok)
                return;
            ctx.forgetChat(id);
            // The page may have gone on to the main chat already, as the list no longer has this one.
            (document.querySelector<HTMLElement>('.main-chat-link') ?? document.getElementById('main'))?.focus({ preventScroll: true });
        });
    }, { label: 'Delete chat', danger: true, detail: h('div', {}, schedules, deletedWords(ctx.delivery.left(id), hasDraft, its !== null && its.length > 0, chats.usedBy(id).map(user => chats.called(user)))) });
}
function chatForm(ctx: AppContext, id?: string): void {
    const chat = ctx.state.chats.find((item) => item.id === id);
    // Said here: the page behind the dialog can't be reached, or heard.
    const problem = h('p', { class: 'notice text-small', role: 'alert', hidden: true });
    const failed = (why: string): void => {
        if (!form.isConnected) {
            ctx.toast(why, true);
            return;
        }
        problem.textContent = why;
        problem.hidden = false;
    };
    const form = h('form', { class: 'stack' }, field('Chat name', 'title', chat?.title ?? '', { placeholder: 'A thought worth keeping', required: true }), problem, h('button', { class: 'button primary', type: 'submit' }, chat ? 'Save name' : 'Create side chat'));
    // As it's opened, what it shares (WO-082): the demo's chats share nothing with the agent.
    if (!chat && ctx.sideChats !== undefined)
        problem.before(sharingChoice('shared'));
    const ref = ctx.dialogs.open(chat ? 'Rename side chat' : 'New side chat', form);
    // As long as Hatchling keeps one.
    const name = form.querySelector('input');
    if (ctx.sideChats !== undefined && name)
        name.maxLength = 60;
    // Not by `autofocus`: a browser refuses that in a page shown inside another.
    name?.focus({ preventScroll: true });
    let isAsked = false;
    form.addEventListener('submit', (event) => {
        event.preventDefault();
        // Pressed twice, it's one chat.
        if (isAsked)
            return;
        isAsked = true;
        problem.hidden = true;
        const title = valueOf(form, 'title');
        const opening = chat || ctx.sideChats === undefined ? ctx.run(chat ? { type: 'chat.rename', id: chat.id, title } : { type: 'chat.create', title }, false, failed) : openChat(ctx.sideChats, title, sharingOf(form), said => ctx.toast(said), failed);
        void opening.then((result) => {
            isAsked = false;
            if (!result.ok)
                return;
            ref.close();
            // Renamed, a chat that isn't open stays so, connected to Hatchling: the owner may be writing in this one.
            if (chat && ctx.sideChats !== undefined)
                return;
            ctx.navigate('chat', result.id ?? chat?.id ?? 'main');
            // Ready to type in, but not where that would bring up a phone's keyboard.
            if (ctx.sideChats !== undefined && innerWidth > 800)
                document.getElementById('message-input')?.focus({ preventScroll: true });
        });
    });
}
function sideChatOptions(ctx: AppContext): HTMLElement {
    const options = menu('Side chat options', [
        { label: 'Keep chat panel visible', icon: 'check', action: () => { void ctx.run({ type: 'settings.chat-panel', value: !ctx.state.settings.keepChatPanelVisible }, true); } },
        ...(ctx.state.mode === 'live' ? [] : [{ label: 'Show archived chats', icon: 'folder' as const, separatorBefore: true, action: () => { ctx.ui.showArchived = !ctx.ui.showArchived; ctx.render(); } }]),
    ]);
    options.classList.add('side-chat-options');
    options.querySelector('summary')?.setAttribute('data-tooltip', 'Side chat options');
    options.querySelector('.menu-popover')?.setAttribute('role', 'menu');
    const controls = options.querySelectorAll<HTMLButtonElement>('.menu-popover > button');
    for (const [index, control] of controls.entries()) {
        const checked = index === 0 ? ctx.state.settings.keepChatPanelVisible : ctx.ui.showArchived;
        control.setAttribute('role', 'menuitemcheckbox');
        control.setAttribute('aria-checked', String(checked));
        if (index === 0 && !checked)
            control.querySelector('svg')?.classList.add('unchecked-mark');
        if (index === 1 && checked)
            control.append(icon('check', 13));
    }
    return options;
}
