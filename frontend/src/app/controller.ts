import { pauseNote } from './pause-note.js';
import { callForm, callNote, reachWords } from '../features/chat/call.js';
import { endRing } from '../features/chat/call-ring.js';
import { writeRouteHash } from './route-location.js';
import { ContentLoading } from './content-loading.js';
import { keepRead, readOnOpen } from './keep-read.js';
import { leaveLibrary, openLibrary } from './library-place.js';
import { FrameDraw } from './frame-draw.js';
import { leave, PageMotion } from './page-motion.js';
import { ApprovalReview } from '../features/approvals/review.js';
import { connectionSeen } from '../features/connection/standing.js';
import type { TaskApprovalPort } from '../session/task-approvals.js';
import type { CodePort } from '../session/codes.js';
import type { CallPort } from '../session/call.js';
import type { InboxPort } from '../session/inbox.js';
import type { AgentFilesPort } from '../session/agent-files.js';
import type { AttentionPort } from '../session/attention.js';
import type { KeptListsPort } from '../session/kept-lists.js';
import type { ScheduleEditPort } from '../session/schedule-edit.js';
import type { ConversationPort } from '../session/conversations.js';
import type { SideChatsPort } from '../session/side-chats.js';
import type { UsagePort } from '../session/usage.js';
import type { SetupPort } from '../session/setup.js';
import { renderSetup } from '../features/setup/setup.js';
import type { ModelPort } from '../session/model.js';
import type { GoalsPort } from '../session/goals.js';
import type { FeedPort } from '../session/feed.js';
import type { IdeasPort } from '../session/ideas.js';
import type { ReviewPort } from '../session/review.js';
import type { SaidPort } from '../session/said.js';
import type { BlockedSitesPort } from '../session/blocked-sites.js';
import type { RunsPort } from '../session/runs.js';
import type { HappeningsPort } from '../session/happenings.js';
import type { MemoryDetailsPort } from '../session/memory.js';
import { boxed, ChatDelivery } from '../features/chat/delivery.js';
import type { ChatSessionPort } from '../session/chat-session.js';
import { ChatParts } from './chat-part.js';
import { ChatPlaces } from './chat-place.js';
import { chatBox } from './chat-words.js';
import { ComposerDrafts } from '../features/chat/drafts.js';
import { resolveChatId } from '../features/chat/chat-header.js';
import { chatName, deletedElsewhere, holdsUnsent } from '../features/chat/side-chats.js';
import type { LeftWords } from '../features/chat/side-chats.js';
import { setChatNavigationOpen } from '../features/chat/chat-navigation.js';
import { animateChatNavigation } from '../features/chat/navigation-motion.js';
import { openBrowserSession } from '../features/browser/session.js';
import { icon } from '../components/icons.js';
import { setContextOpen } from '../features/context/presence.js';
import { openShortcuts } from './support.js';
import { ArtifactDock } from '../components/dock.js';
import { installTooltips, installFloatingMenus, keepOpenMenu } from '../components/floating.js';
import { openMemoryViewer } from '../features/library/memory-viewer.js';
import { disposeIconMotion } from '../components/motion.js';
import { applyAppearance } from '../features/settings/appearance.js';
import type { AppContext, Route, UiState } from './context.js';
import type { ArtifactFormat, Command, CommandResult, DeepReadonly, DownloadPayload, Message, ProtocolAdapter } from '../protocol/models.js';
import { isPressed, unlessPressed, watchPresses } from '../components/press.js';
import { growBefore, h, handKeyboardOn, overlap, replacePreservingFocus } from '../components/dom.js';
import { DialogManager } from '../components/dialog.js';
import { conversationsFor, waitForModel } from '../features/chat/model-wait.js';
import { WaitingCards } from '../features/approvals/waiting.js';
import { button, emptyState, iconButton, markdown } from '../components/ui.js';
import { renderRail, renderSidebar, primaryAreas } from './navigation.js';
import { openScenarios } from './scenarios.js';
import { fitComposer, growChat, renderChat, writeOn } from '../features/chat/chat.js';
import { openActivity } from '../features/activity/activity.js';
import { renderContextPanel } from '../features/context/panel.js';
import { renderLibrary, createArtifactDialog } from '../features/library/library.js';
import { openViewer } from '../features/library/viewer.js';
import { renderGoals } from '../features/goals/goals.js';
import { renderIdeas } from '../features/ideas/ideas.js';
import { renderFeed } from '../features/feed/feed.js';
import { renderMemory } from '../features/memory/memory.js';
import { hasUnsavedNotes } from '../features/memory/note.js';
import type { FileTray } from '../features/chat/file-tray.js';
import { trayFor } from '../features/chat/file-in.js';
import { guardDrops } from '../features/chat/file-drop.js';
import { renderSchedule, renderNotifications } from '../features/schedule/schedule.js';
import { renderBrowser } from '../features/browser/browser.js';
import { openSearch } from '../features/search/search.js';
import { openSettings } from '../features/settings/settings.js';
import { withCommands } from '../components/commands.js';
function isRoute(value: string): value is Route { return ['chat', 'search', 'feed', 'ideas', 'goals', 'library', 'browser', 'memory', 'schedule', 'notifications', 'published', 'setup'].includes(value); }
const routeTitles: Readonly<Record<Route, string>> = { chat: 'Chat', search: 'Search', feed: 'Feed', ideas: 'Ideas', goals: 'Goals', library: 'Library', browser: 'Browser', memory: 'Memory', schedule: 'Schedule', notifications: 'Notifications', published: 'Published', setup: 'Set up' };
const NOT_THERE = 'That conversation is no longer available. Opened Main chat.';
/** Composition/controller: UI view state is local; product mutations cross the adapter only. */
export class App implements AppContext {
    readonly ui: UiState = { sideChatsOpen: true, connectorChatsOpen: true, fileImports: new Map(), preparingChats: new Set(), navigationWidth: 240, route: 'chat', chatId: 'reference', libraryFilter: 'all', search: '', navSearch: '', draft: '', navOpen: window.innerWidth > 800, pageNavOpen: false, lastMotionRoute: null, contextOpen: window.innerWidth > 1100, contextTab: 'identity', contextScroll: new Map(), recentChatIds: ['reference', 'chat-0', 'main', 'chat-1', 'chat-2', 'chat-3'], libraryLayout: 'grid', librarySort: 'opened', selectionMode: false, selectedArtifacts: new Set<string>(), goalFilter: 'active', goalExamples: false, ideaExamples: false, feedPromptOpen: false, systemSort: 'asc', ideaFilter: 'suggested', memoryFilter: 'profile', keptFilter: 'all', saidFind: '', scheduleFilter: 'all', showArchived: false, attachmentNames: [], systemFolder: '', systemExpanded: new Set<string>(), systemSelected: '', publicationId: '' };
    readonly delivery: ChatDelivery;
    readonly tray: FileTray | undefined;
    readonly contentLoading: ContentLoading;
    readonly approvals: ApprovalReview;
    readonly dialogs: DialogManager;
    get call(): CallPort | undefined {
        return this.adapter.call;
    }
    get inbox(): InboxPort | undefined {
        return this.adapter.inbox;
    }
    get agentFiles(): AgentFilesPort | undefined {
        return this.adapter.agentFiles;
    }
    get codes(): CodePort | undefined {
        return this.adapter.codes;
    }
    get conversations(): ConversationPort | undefined {
        const port = this.adapter.conversations;
        return port === undefined ? undefined : conversationsFor(this, port);
    }
    get sideChats(): SideChatsPort | undefined {
        return this.adapter.sideChats;
    }
    get usage(): UsagePort | undefined {
        return this.adapter.usage;
    }
    get model(): ModelPort | undefined {
        return this.adapter.model;
    }
    get setup(): SetupPort | undefined {
        return this.adapter.setup;
    }
    get goals(): GoalsPort | undefined {
        return this.adapter.goals;
    }
    get feed(): FeedPort | undefined {
        return this.adapter.feed;
    }
    get ideas(): IdeasPort | undefined {
        return this.adapter.ideas;
    }
    get review(): ReviewPort | undefined {
        return this.adapter.review;
    }
    get blocks(): BlockedSitesPort | undefined {
        return this.adapter.blocks;
    }
    get runs(): RunsPort | undefined {
        return this.adapter.runs;
    }
    get memoryDetails(): MemoryDetailsPort | undefined {
        return this.adapter.memoryDetails;
    }
    get whatYouSaid(): SaidPort | undefined {
        return this.adapter.whatYouSaid;
    }
    get attention(): AttentionPort | undefined {
        return this.adapter.attention;
    }
    get scheduleEdits(): ScheduleEditPort | undefined {
        return this.adapter.scheduleEdits;
    }
    get happenings(): HappeningsPort | undefined {
        return this.adapter.happenings;
    }
    get keptLists(): KeptListsPort | undefined {
        return this.adapter.keptLists;
    }
    readonly dock: ArtifactDock;
    private readonly disposeTooltips: () => void;
    private readonly disposeMenus: () => void;
    private artifactOrigin: string | null = null;
    private dockNavigation: boolean | null = null;
    private readonly unsubscribe: () => void;
    private readonly chatPlaces = new ChatPlaces();
    /** The chat in sight is about to go to an end of it that isn't drawn: where it is now isn't looked at. */
    private isLeaving = false;
    private quietTimer = 0;
    readonly chatParts = new ChatParts(chatId => this.chatPlaces.sight(`chat-${chatId}`));
    /** Tells when the chat in sight is given another size: a document beside it, a notice, another window. */
    private readonly chatSize = typeof ResizeObserver === 'function' ? new ResizeObserver(() => { this.lookAtChat(); }) : null;
    private readonly drafts = new ComposerDrafts();
    private readQueued = false;
    /** What the broker changes is drawn at the next frame, once (#528); what the owner does, at once. */
    private motion: PageMotion | undefined;
    private readonly frame = new FrameDraw(() => this.render(), window);
    private readonly colorScheme = window.matchMedia('(prefers-color-scheme: light)');
    private lastViewportWidth = window.innerWidth;
    /** Where a call's note is while something covers the page it's on. */
    private readonly callRoot = h('div', { id: 'call-root' });
    /** Tells when the page is given another width with nothing drawn, as the list beside it is dragged. */
    private readonly callSize = typeof ResizeObserver === 'function' ? new ResizeObserver(() => { this.layCall(); }) : null;
    private readonly waiting = new WaitingCards();
    /** Says that a choice of a model is on its way, and what else has no words on the page, to who hears it: never drawn anew. */
    private readonly modelSaid = h('div', { id: 'model-said', class: 'sr-only', role: 'status' });
    private lastViewportHeight = window.innerHeight;
    constructor(readonly adapter: ProtocolAdapter & {
        readonly chatSession?: ChatSessionPort;
        readonly taskApprovals?: TaskApprovalPort;
        readonly codes?: CodePort;
        readonly call?: CallPort;
        readonly inbox?: InboxPort;
        readonly agentFiles?: AgentFilesPort;
        readonly conversations?: ConversationPort;
        readonly sideChats?: SideChatsPort;
        readonly usage?: UsagePort;
        readonly model?: ModelPort;
        readonly setup?: SetupPort;
        readonly goals?: GoalsPort;
        readonly feed?: FeedPort;
        readonly ideas?: IdeasPort;
        readonly review?: ReviewPort;
        readonly blocks?: BlockedSitesPort;
        readonly runs?: RunsPort;
        readonly memoryDetails?: MemoryDetailsPort;
        readonly whatYouSaid?: SaidPort;
        readonly attention?: AttentionPort;
        readonly scheduleEdits?: ScheduleEditPort;
        readonly happenings?: HappeningsPort;
        readonly keptLists?: KeptListsPort;
    }, private readonly root: HTMLElement, dialogRoot: HTMLElement, private readonly toastRoot: HTMLElement) {
        this.dialogs = new DialogManager(dialogRoot, () => { this.acknowledgeVisible(); this.waiting.say(this); });
        this.dock = new ArtifactDock(dialogRoot, this.onDockChange);
        dialogRoot.after(this.callRoot, this.waiting.root, this.modelSaid);
        this.contentLoading = new ContentLoading(this.render);
        this.delivery = new ChatDelivery(adapter, this.render, undefined, this.frame.soon);
        this.delivery.sharing = chatId => this.sideChats?.sharing(chatId) ?? null;
        this.approvals = new ApprovalReview(adapter.taskApprovals, this.render, undefined, this.frame.soon);
        this.tray = adapter.inbox === undefined ? undefined : trayFor(this, adapter.inbox, chatId => this.drafts.read(chatId).text, this.frame.soon);
        for (const draft of this.delivery.savedDrafts())
            this.drafts.save(draft.chatId, draft.text, draft.attachments);
        const recovered = this.drafts.read(this.ui.chatId);
        this.ui.draft = recovered.text;
        this.ui.attachmentNames = [...recovered.attachments];
        this.disposeTooltips = installTooltips();
        this.disposeMenus = installFloatingMenus();
        const stopHearing = adapter.subscribe(this.frame.soon);
        const step = (): void => this.tray?.step();
        const stopSteps = [adapter.subscribe(step), this.delivery.subscribe(step), this.delivery.subscribe(() => connectionSeen(this)), guardDrops(window), waitForModel(this, this.modelSaid, this.frame.soon)];
        this.unsubscribe = () => {
            stopHearing();
            for (const stop of stopSteps)
                stop();
        };
        window.addEventListener('beforeunload', this.beforeUnload);
        window.addEventListener('hashchange', this.readLocation);
        window.addEventListener('popstate', this.readLocation);
        window.addEventListener('resize', this.onResize);
        root.addEventListener('input', this.beforeInput, true);
        root.addEventListener('input', this.lookAtChat);
        window.addEventListener('keydown', this.onKeyboard);
        window.addEventListener('keydown', this.onStopSpeaking, true);
        window.addEventListener('focus', this.onFocus);
        this.stopPresses = watchPresses(window);
        document.addEventListener('click', this.closeMenus);
        this.ui.navOpen = window.innerWidth > 800 && this.state.settings.keepChatPanelVisible;
        this.colorScheme.addEventListener('change', this.render);
        document.addEventListener('visibilitychange', this.acknowledgeVisible);
        window.addEventListener('focus', this.acknowledgeVisible);
        this.stopReading = keepRead(this);
        this.readLocation();
        this.placed = true;
        this.startFocus();
    }
    get state(): ReturnType<ProtocolAdapter['getSnapshot']> { return this.adapter.getSnapshot(); }
    private readonly stopReading: () => void;
    private readonly stopPresses: () => void;
    private ended = false;
    /** Back from a terminal or another tab, the chip, the checklist and the pause's note read what's changed. */
    private readonly onFocus = (): void => {
        void this.adapter.model?.refresh();
        void this.adapter.setup?.refresh();
    };
    render = (): void => {
        // Something begun before the end can finish after it, and what stands here now isn't the app's.
        if (this.ended)
            return;
        // Nothing is drawn under a press, whatever asked for it: what's held down would be another as it's let go, and never clicked.
        if (isPressed()) {
            this.frame.soon();
            return;
        }
        const active = document.activeElement;
        this.frame.cancel();
        const gone = this.letGo();
        this.saveComposer();
        this.delivery.sync();
        // Which messages are drawn depends on where the owner is.
        this.placeChat();
        if (this.ui.route === 'chat' && !this.mayBeThere(this.ui.chatId)) {
            const available = resolveChatId(this.state.chats, this.ui.chatId);
            if (available) {
                // One that was here went as the owner deleted it. This one is only in the address.
                if (this.sideChats !== undefined && this.shownChat !== this.ui.chatId)
                    this.toast(NOT_THERE);
                this.selectChat(available);
                writeRouteHash('#chat/main', true);
            }
        }
        if (this.state.chats.some(chat => chat.id === this.ui.chatId))
            this.shownChat = this.ui.chatId;
        const previousChat = this.root.querySelector<HTMLElement>('.conversation-toolbar')?.dataset['chatId'];
        const previousSidebar = this.root.querySelector('.route-chat .navigation-panel') !== null;
        applyAppearance(this.state.settings);
        const characterName = this.state.settings.name.trim() || 'hatchling';
        // The note can be behind a dialog, or this page behind another tab: its title says it too.
        document.title = `${this.call?.current().kind === 'on' ? 'On a call · ' : ''}${routeTitles[this.ui.route]} — ${characterName}`;
        const contextualSidebar = this.ui.route === 'chat' || this.ui.route === 'library';
        const needsSidebar = contextualSidebar || this.ui.pageNavOpen;
        const sidebarOpen = contextualSidebar ? this.ui.navOpen : this.ui.pageNavOpen;
        const showContext = !this.dock.isOpen && this.ui.contextOpen && ['chat', 'browser'].includes(this.ui.route);
        const shell = h('div', { class: `app-shell route-${this.ui.route} ${needsSidebar && sidebarOpen ? 'with-navigation' : ''} ${showContext ? 'with-context' : ''} ${this.ui.route === 'chat' && !this.state.settings.keepChatPanelVisible ? 'transient-navigation' : ''}` }, renderRail(this));
        if (needsSidebar && sidebarOpen)
            shell.append(renderSidebar(this));
        // Another list on the same page starts at its top.
        const lists: Partial<Record<Route, string>> = { goals: this.ui.goalFilter, library: this.ui.libraryFilter, ideas: this.ui.ideaFilter, memory: this.ui.memoryFilter };
        const main = h('main', { id: 'main', class: 'main-region', 'data-scroll': `${this.ui.route} ${lists[this.ui.route] ?? ''}`, tabindex: -1 });
        if (this.ui.route !== 'chat')
            main.append(h('div', { class: 'mobile-page-toolbar' }, iconButton('panel', 'Toggle navigation', () => {
                if (contextualSidebar)
                    this.ui.navOpen = !this.ui.navOpen;
                else
                    this.ui.pageNavOpen = !this.ui.pageNavOpen;
                this.render();
            }), h('span', {}, 'hatchling'), iconButton('settings', 'Open settings', () => this.openSettings())));
        // Paused, every page says so, with the switch to resume (WO-070).
        const paused = pauseNote(this);
        if (paused !== null) {
            main.classList.add('has-pause-notice');
            main.append(paused);
        }
        // So does a call, as the microphone is open on every page (WO-049).
        const onCall = callNote(this);
        const isOnCall = this.call?.current().kind === 'on';
        if (onCall !== null) {
            main.classList.add('has-pause-notice');
            main.append(onCall);
            // As it was, until this page's width is known: what was scrolled is put back before that.
            const form = this.root.querySelector<HTMLElement>('.main-region')?.dataset['call'];
            if (isOnCall && form !== undefined)
                main.dataset['call'] = onCall.dataset['form'] = form;
        }
        switch (this.ui.route) {
            case 'chat':
                main.append(renderChat(this));
                break;
            case 'search':
                main.append(renderChat(this));
                break;
            case 'setup':
                main.append(renderSetup(this));
                break;
            case 'library':
                main.append(renderLibrary(this));
                break;
            case 'goals':
                main.append(renderGoals(this));
                break;
            case 'ideas':
                main.append(renderIdeas(this));
                break;
            case 'feed':
                main.append(renderFeed(this));
                break;
            case 'browser':
                main.append(renderBrowser(this));
                break;
            case 'memory':
                main.append(renderMemory(this));
                break;
            case 'schedule':
                main.append(renderSchedule(this));
                break;
            case 'notifications':
                main.append(renderNotifications(this));
                break;
            case 'published': {
                const publication = this.state.publications.find((item) => item.id === this.ui.publicationId);
                main.append(publication ? h('div', { class: 'page published-page reading-wide' }, h('div', { class: 'notice' }, 'Approved static snapshot · local preview, not a public hosted link'), h('header', { class: 'page-header' }, h('h1', {}, publication.title)), h('p', { class: 'muted text-small' }, `Approved version ${publication.version}. Later edits do not change this snapshot.`), markdown(publication.content, true, { links: this.state.mode === 'scripted' }), button('Back to library', () => this.navigate('library'))) : emptyState('file', this.state.mode === 'live' ? 'This snapshot isn’t here.' : 'This snapshot is not in this local workspace.', this.state.mode === 'live' ? '' : 'Shared demo links only work in the browser that approved them.'));
                break;
            }
        }
        shell.append(main);
        if (showContext) {
            const backdrop = h('button', { class: 'context-backdrop', type: 'button', 'aria-label': 'Dismiss agent panel' });
            backdrop.addEventListener('click', () => setContextOpen(this, false));
            shell.append(backdrop, renderContextPanel(this));
        }
        if (needsSidebar && sidebarOpen) {
            const backdrop = h('button', { class: 'navigation-backdrop', type: 'button', 'aria-label': 'Dismiss navigation' });
            backdrop.addEventListener('click', () => { this.ui.pageNavOpen = false; setChatNavigationOpen(this, false, true); });
            shell.append(backdrop);
        }
        // Moved by the owner since it was last looked at, perhaps. This one is about to go: it needs no more messages.
        this.placeChat();
        const wasInChat = active instanceof HTMLElement && active.closest('.chat-scroll') !== null;
        const wasAt = active instanceof HTMLElement ? active.closest<HTMLElement>('[data-message-id]')?.dataset['messageId'] : undefined;
        disposeIconMotion(this.root);
        // The chat's open menu stays open, unless it's another chat's now.
        const reopenMenu = previousChat === this.ui.chatId ? keepOpenMenu(this.root) : (): void => undefined;
        const motion = this.motion ??= new PageMotion(this.root);
        const seen = motion.look();
        replacePreservingFocus(this.root, shell);
        // The agent's profile is the same one, moved to the new page, and loses the keyboard on the way.
        if (active instanceof HTMLElement && document.activeElement === document.body && this.root.contains(active))
            active.focus({ preventScroll: true });
        // So that the keyboard isn't left on what a document is about to put out of reach.
        this.dock.syncAccessibility();
        this.layCall();
        // What lies over the page doesn't cover the note, or stop it being used.
        const isCovered = onCall !== null && (this.dock.coversConversation || [...this.root.querySelectorAll('.navigation-panel, .context-panel, .navigation-backdrop, .context-backdrop')].some(panel => overlap(panel, onCall)));
        // A wide window has room for the card beside the agent's panel. Elsewhere it lies over the foot of what covers the page.
        const isBeside = isCovered && isOnCall && showContext && innerWidth > 800;
        if (isCovered) {
            main.classList.toggle('has-pause-notice', paused !== null);
            // The page keeps the card's room, so its words stay where they are as the panel comes.
            if (!isBeside || main.dataset['call'] !== 'card')
                main.removeAttribute('data-call');
            if (isOnCall)
                onCall.dataset['form'] = isBeside ? 'card' : 'row';
        }
        replacePreservingFocus(this.callRoot, ...(isCovered ? [onCall] : []));
        // What the note lies over keeps that much room at its end, so nothing stays under it.
        document.documentElement.style.setProperty('--call-room', `${isCovered && !isBeside ? onCall.offsetHeight : 0}px`);
        if (onCall !== null)
            reachWords(onCall);
        this.callSize?.disconnect();
        if (isOnCall)
            this.callSize?.observe(main);
        reopenMenu();
        this.waiting.say(this);
        animateChatNavigation(this.root, previousChat, previousSidebar);
        const stream = this.root.querySelector<HTMLElement>('.chat-scroll');
        const streamKey = stream?.dataset['scroll'];
        if (stream && streamKey) {
            // Given its height first: the chat's own depends on it.
            fitComposer(this.root);
            const box = chatBox(stream);
            this.showChatPlace(this.chatPlaces.draw(streamKey, box, this.said()));
            this.fillChat(stream, streamKey, true);
            // What had the keyboard is far from what's read, and isn't drawn any more: it goes on from there.
            if (wasInChat && document.activeElement === document.body)
                // On the message it was on, or, where that's gone, on what's in sight.
                this.focusRow([wasAt, this.chatPlaces.sight(streamKey).top, this.messagesInSight().at(-1)?.id].find(id => this.messageRow(id ?? undefined)) ?? undefined);
            stream.addEventListener('scroll', this.lookAtChat, { passive: true });
            stream.addEventListener('scroll', this.acknowledgeVisible, { passive: true });
            this.root.querySelector('.jump-to-latest')?.addEventListener('click', () => {
                // The chat's end isn't drawn: there's no way to scroll there from here.
                if (chatBox(stream).hasLater)
                    this.showEnd('later');
                else
                    this.chatPlaces.go(streamKey);
            }, { capture: true });
            this.chatSize?.disconnect();
            this.chatSize?.observe(stream);
        }
        // Once everything is where it stays.
        motion.move(seen);
        const contextBody = this.root.querySelector<HTMLElement>('.context-body');
        if (contextBody)
            contextBody.scrollTop = this.ui.contextScroll.get(this.ui.contextTab) ?? 0;
        this.dock.syncAccessibility();
        this.acknowledgeVisible();
        // What's typed next isn't meant for the chat that's there now.
        if (gone.some(chat => chat.wasOpen) && document.activeElement?.id === 'message-input')
            document.getElementById('main')?.focus({ preventScroll: true });
        for (const { title, left, isOwn } of gone)
            deletedElsewhere(this, title, left, isOwn);
    };
    /** The chat that was last on the page. */
    private shownChat = '';
    /** Whether the chat `chatId` is there, or may be, as the app doesn't know yet. */
    private mayBeThere(chatId: string): boolean {
        return this.state.chats.some(chat => chat.id === chatId) || this.sideChats?.mayHave(chatId) === true;
    }
    /** Lets go of the chats that aren't there any more, the open one for the main chat, and gives what the owner had left in each. */
    private letGo(): readonly {
        readonly title: string;
        readonly left: LeftWords;
        readonly wasOpen: boolean;
        readonly isOwn: boolean;
    }[] {
        // The demo doesn't say which went: the one open there takes what was written in it along.
        if (this.sideChats === undefined && !this.mayBeThere(this.ui.chatId))
            this.forgetChat(this.ui.chatId);
        return (this.sideChats?.gone() ?? []).map(({ id, title, isOwn }) => {
            const wasOpen = this.ui.chatId === id;
            const draft = wasOpen ? this.ui.draft : this.drafts.read(id).text;
            const { unsent, unsure } = this.delivery.left(id);
            const left = { unsent: [boxed(unsent).text, draft].filter(text => text.trim() !== '').join('\n\n'), unsure: boxed(unsure).text };
            this.forgetChat(id);
            if (wasOpen) {
                this.selectChat('main');
                if (this.ui.route === 'chat')
                    writeRouteHash('#chat/main', true);
            }
            return { title, left, wasOpen, isOwn };
        });
    }
    forgetChat(chatId: string): void {
        this.delivery.drop(chatId);
        this.drafts.save(chatId, '', []);
        if (chatId === this.ui.chatId) {
            this.ui.draft = '';
            this.ui.attachmentNames = [];
        }
        this.ui.recentChatIds = this.ui.recentChatIds.filter(id => id !== chatId);
    }
    navigate = (route: Route, detail?: string): void => {
        const previousRoute = this.ui.route;
        const previousChat = this.ui.chatId;
        const previousSidebar = this.ui.navOpen;
        if (this.dock.keepsRail && this.dock.coversConversation)
            this.dock.close();
        if (route === 'search') {
            this.openSearch();
            return;
        }
        if (route !== 'chat' || (detail && detail !== this.ui.chatId))
            this.artifactOrigin = null;
        if (route === 'chat')
            this.selectChat(detail ?? 'main');
        leaveLibrary(this.ui, route);
        this.ui.route = route;
        this.ui.pageNavOpen = false;
        if (route === 'library')
            openLibrary(this.ui, this.adapter.inbox, detail ?? '');
        if (route === 'library' && detail?.startsWith('system')) {
            this.ui.systemFolder = detail.slice(7);
            this.ui.navSearch = '';
        }
        if (route === 'published')
            this.ui.publicationId = detail ?? '';
        readOnOpen(this, route, 'press');
        if (window.innerWidth <= 800)
            this.ui.navOpen = false;
        else if (route === 'library' || route === 'chat')
            this.ui.navOpen = route === 'library' || (this.state.settings.keepChatPanelVisible && (previousRoute !== 'chat' || previousSidebar));
        const resolvedDetail = route === 'chat' ? this.ui.chatId : detail;
        const hash = `#${route}${resolvedDetail ? `/${encodeURIComponent(resolvedDetail)}` : ''}`;
        writeRouteHash(hash);
        this.render();
        if (route === 'chat' && (previousRoute !== 'chat' || previousChat !== this.ui.chatId))
            document.getElementById('chat-navigation-toggle')?.focus({ preventScroll: true });
    };
    run = async (command: Command, silent = false, failed: (why: string) => void = why => this.toast(why, true)): Promise<CommandResult> => {
        const loadingToken = command.type === 'feed.generate' ? this.contentLoading.begin('feed', this.state.posts.length > 0) : null;
        if (command.type === 'feed.generate' && loadingToken === null)
            return { ok: false, message: 'Feed generation is already in progress.' };
        try {
            const result = await this.adapter.execute(command);
            // What the command changed is on the page before its caller goes on, unless something's held down: it's drawn as that's let go.
            this.frame.flush();
            if (loadingToken !== null)
                this.contentLoading.finish('feed', loadingToken, result.ok, result.message);
            if (!result.ok)
                failed(result.message);
            else if (!silent)
                this.toast(result.message);
            if (result.ok && result.download)
                this.download(result.download);
            return result;
        }
        catch {
            const message = 'That action could not finish. Your last saved state is still available.';
            if (loadingToken !== null)
                this.contentLoading.finish('feed', loadingToken, false, message);
            failed(message);
            return { ok: false, message };
        }
    };
    hear = (words: string): void => {
        this.modelSaid.textContent = words;
    };
    toast = (message: string, error = false): void => {
        if (!message)
            return;
        const toast = h('div', { class: `toast ${error ? 'error' : ''}`, role: error ? 'alert' : 'status' }, icon(error ? 'warning' : 'check', 20), h('span', {}, ...withCommands(message)), iconButton('close', 'Dismiss notification', () => leave(toast)));
        this.toastRoot.append(toast);
        window.setTimeout(() => leave(toast), error ? 9000 : 4800);
    };
    openSettings = (tab?: string): void => { openSettings(this, tab); };
    openArtifact = (id: string): void => {
        const activity = document.querySelector<HTMLDialogElement>('.activity-dialog');
        if (activity) {
            this.artifactOrigin = activity.dataset['threadId'] ?? null;
            // Suspend rather than stack; activity's view cache retains selection and both scrolls.
            this.dialogs.closeAll();
        }
        openViewer(this, id, () => {
            const origin = this.artifactOrigin;
            this.artifactOrigin = null;
            if (origin)
                this.openThread(origin);
        });
    };
    openMemoryDocument = (id: string): void => { this.artifactOrigin = null; openMemoryViewer(this, id); };
    prefillComposer = (text: string): void => {
        if (this.state.chats.find(item => item.id === this.ui.chatId)?.channelId)
            this.navigate('chat', 'main');
        if (this.ui.route !== 'chat')
            this.navigate('chat', this.ui.chatId);
        this.ui.draft = this.ui.draft.trim() ? `${this.ui.draft.trimEnd()}\n${text}` : text;
        this.render();
        const input = document.querySelector<HTMLTextAreaElement>('#message-input');
        if (input)
            writeOn(input);
    };
    /** Whatever became of the chat: one that was deleted may not be let go of yet, and its words are the owner's till then (`letGo`). */
    saveComposer(): void {
        this.drafts.save(this.ui.chatId, this.ui.draft, this.ui.attachmentNames);
        this.delivery.saveDraft(this.ui.chatId, this.ui.draft, this.ui.attachmentNames);
    }
    completeQueuedDraft = (chatId: string, text: string, attachments: readonly string[]): void => {
        this.saveComposer();
        const draft = this.drafts.read(chatId);
        const remainingText = draft.text.trim() === text ? '' : draft.text;
        const remainingFiles = draft.attachments.filter(id => !attachments.includes(id));
        this.drafts.save(chatId, remainingText, remainingFiles);
        this.delivery.saveDraft(chatId, remainingText, remainingFiles);
        if (this.ui.chatId === chatId) {
            this.ui.draft = remainingText;
            this.ui.attachmentNames = remainingFiles;
        }
    };
    stageAttachment = (chatId: string, id: string): void => {
        this.saveComposer();
        const draft = this.drafts.read(chatId);
        const attachments = [...new Set([...draft.attachments, id])];
        this.drafts.save(chatId, draft.text, attachments);
        this.delivery.saveDraft(chatId, draft.text, attachments);
        if (this.ui.chatId === chatId)
            this.ui.attachmentNames = attachments;
    };
    recoverComposer = (chatId: string, text: string, attachments: readonly string[]): void => {
        if (!this.mayBeThere(chatId))
            return;
        this.drafts.save(this.ui.chatId, this.ui.draft, this.ui.attachmentNames);
        const recovered = this.drafts.recover(chatId, text, attachments);
        this.delivery.saveDraft(chatId, recovered.text, recovered.attachments);
        if (chatId === this.ui.chatId) {
            // The caret stays by the letters it's at, though words go before them.
            const input = document.getElementById('message-input');
            if (input instanceof HTMLTextAreaElement)
                growBefore(input, recovered.text);
            this.ui.draft = recovered.text;
            this.ui.attachmentNames = [...recovered.attachments];
            this.render();
        }
        else {
            this.toast(`Your message wasn’t sent. It’s in its message box again, in ${chatName(this, chatId)}, with why.`, true);
        }
    };
    openBrowser = (id: string): void => { openBrowserSession(this, id); };
    openThread = (id: string): void => { openActivity(this, id); };
    openScenarios = (): void => { openScenarios(this); };
    openSearch = (): void => { openSearch(this); };
    private acknowledgeVisible = (): void => {
        if (this.readQueued)
            return;
        this.readQueued = true;
        queueMicrotask(() => {
            this.readQueued = false;
            // Nothing's drawn under a press, so what came meanwhile isn't seen yet: looked at once that's let go.
            if (isPressed()) {
                unlessPressed(this.acknowledgeVisible);
                return;
            }
            // A hidden page draws nothing: read the chat as it is now.
            this.frame.flush();
            if (this.delivery.history(this.ui.chatId).phase !== 'ready' || this.delivery.connection.kind !== 'ready' || document.visibilityState !== 'visible' || this.root.inert || this.dock.coversConversation || this.ui.route !== 'chat' || document.querySelector('dialog:modal'))
                return;
            const stream = this.root.querySelector<HTMLElement>('.chat-scroll');
            if (!stream || chatBox(stream).hasLater || stream.scrollHeight - stream.scrollTop - stream.clientHeight > 60)
                return;
            if (this.state.chats.find((chat) => chat.id === this.ui.chatId)?.unread)
                void this.run({ type: 'chat.read', id: this.ui.chatId }, true);
        });
    };
    private selectChat(requestedId: string): void {
        const id = this.mayBeThere(requestedId) ? requestedId : resolveChatId(this.state.chats, requestedId) ?? requestedId;
        // Not connected, nothing's known of what's still there.
        if (id !== requestedId && this.delivery.connection.kind === 'ready')
            this.toast(NOT_THERE);
        this.ui.recentChatIds = [id, ...this.ui.recentChatIds.filter((other) => other !== id)].slice(0, 6);
        if (id === this.ui.chatId)
            return;
        this.saveComposer();
        this.ui.shownMessage = '';
        this.ui.keyboardMessage = '';
        this.ui.chatId = id;
        const saved = this.drafts.read(id);
        this.ui.draft = saved.text;
        this.ui.attachmentNames = [...saved.attachments];
    }
    createArtifact = (format?: ArtifactFormat): void => { createArtifactDialog(this, format); };
    /** Whether the page the app opened on is drawn: only a move from it takes the keyboard along. */
    private placed = false;
    private readLocation = (): void => {
        const previousRoute = this.ui.route;
        const previousChat = this.ui.chatId;
        const [rawSegment, ...parts] = location.hash.slice(1).split('/');
        const segment = rawSegment || 'chat';
        const raw = parts.join('/');
        let detail = '';
        try {
            detail = decodeURIComponent(raw);
        }
        catch { /* Malformed links fall back to the requested section. */ }
        if (segment === 'search') {
            this.render();
            this.openSearch();
            return;
        }
        if (isRoute(segment)) {
            leaveLibrary(this.ui, segment);
            this.ui.route = segment;
            if (segment === 'chat') {
                this.selectChat(detail || (location.hash ? 'main' : 'reference'));
                this.ui.navOpen = window.innerWidth > 800 && this.state.settings.keepChatPanelVisible && (previousRoute !== 'chat' || this.ui.navOpen);
                if (detail && detail !== this.ui.chatId)
                    writeRouteHash(`#chat/${encodeURIComponent(this.ui.chatId)}`, true);
            }
            if (segment === 'library') {
                openLibrary(this.ui, this.adapter.inbox, detail);
                if (detail.startsWith('system'))
                    this.ui.systemFolder = detail.slice(7);
                if (window.innerWidth > 800)
                    this.ui.navOpen = true;
            }
            if (segment === 'published')
                this.ui.publicationId = detail;
            if (segment !== previousRoute)
                readOnOpen(this, segment, 'address');
        }
        this.render();
        if (this.placed && this.ui.route === 'chat' && previousChat !== this.ui.chatId)
            document.getElementById('chat-navigation-toggle')?.focus({ preventScroll: true });
    };
    /** The app opens ready to type in, but not where that would bring up a phone's keyboard. */
    private startFocus(): void {
        if (this.ui.route === 'chat' && window.innerWidth > 800)
            document.getElementById('message-input')?.focus({ preventScroll: true });
    }
    private onDockChange = (): void => {
        if (this.dock.isOpen && this.dockNavigation === null) {
            this.dockNavigation = this.ui.navOpen;
            if (innerWidth <= 1650)
                this.ui.navOpen = false;
        }
        else if (!this.dock.isOpen && this.dockNavigation !== null) {
            this.ui.navOpen = innerWidth > 800 && this.dockNavigation;
            this.dockNavigation = null;
        }
        this.render();
    };
    stayInChat = (look: string): void => {
        const stream = this.root.querySelector<HTMLElement>('.chat-scroll');
        const key = stream?.dataset['scroll'];
        if (stream && key)
            this.chatPlaces.stay(key, chatBox(stream), look);
    };
    endOfChat = (): void => {
        this.ui.shownMessage = '';
        this.ui.keyboardMessage = '';
        const key = this.root.querySelector<HTMLElement>('.chat-scroll')?.dataset['scroll'];
        if (key)
            this.chatPlaces.end(key);
        this.chatParts.latest(this.ui.chatId);
    };
    showMessage = (id: string): HTMLElement | null => {
        this.ui.shownMessage = id;
        this.chatParts.reach(this.ui.chatId, this.messagesInSight(), id);
        this.render();
        return this.messageRow(id) ?? null;
    };
    showMore = (way: 'earlier' | 'later'): void => {
        const stream = this.root.querySelector<HTMLElement>('.chat-scroll');
        const key = stream?.dataset['scroll'];
        if (!stream || !key)
            return;
        this.placeChat();
        const [first] = this.growChat(stream, key, way);
        this.focusRow(first?.dataset['messageId'])?.scrollIntoView({ block: 'start', behavior: 'instant' });
    };
    showEnd = (way: 'earlier' | 'later'): void => {
        const stream = this.root.querySelector<HTMLElement>('.chat-scroll');
        const wasInChat = stream?.contains(document.activeElement) === true;
        const all = this.messagesInSight();
        const [end, key] = [way === 'earlier' ? all[0] : all.at(-1), stream?.dataset['scroll']];
        if (!end || !key)
            return;
        if (way === 'later')
            this.endOfChat();
        else {
            this.placeChat();
            this.chatParts.reach(this.ui.chatId, all, end.id);
            this.chatPlaces.start(key);
        }
        // Drawn with what the render below looks at: where the chat is now is no place to keep.
        this.isLeaving = true;
        try {
            this.render();
        }
        finally {
            this.isLeaving = false;
        }
        if (wasInChat)
            this.focusRow(end.id);
    };
    private messageRow(id: string | undefined): HTMLElement | undefined {
        return [...this.root.querySelectorAll<HTMLElement>('[data-message-id]')].find(item => item.dataset['messageId'] === id);
    }
    /** Takes the keyboard to the message `id`, where a page drawn anew leaves it, and moves nothing. */
    private focusRow(id: string | undefined): HTMLElement | undefined {
        const row = this.messageRow(id);
        if (row && id !== undefined) {
            this.ui.keyboardMessage = id;
            row.tabIndex = -1;
            row.focus({ preventScroll: true });
        }
        return row;
    }
    private messagesInSight(): DeepReadonly<Message>[] {
        return this.state.messages.filter(message => message.chatId === this.ui.chatId);
    }
    /**
     * Near either end of what's drawn, or with less of it than fills the window twice, more messages are drawn before
     * the owner is there. Not past a button that has the keyboard: it would go out of sight.
     */
    private fillChat(stream: HTMLElement, key: string, isNew = false): void {
        const box = chatBox(stream);
        const view = box.clientHeight;
        if (view === 0)
            return;
        const isFree = (way: 'earlier' | 'later'): boolean => document.activeElement?.id !== `chat-${way}`;
        const next = (): 'earlier' | 'later' | null => {
            if (box.hasEarlier && isFree('earlier') && (this.chatPlaces.sight(key).isAtEnd ? box.scrollHeight < 2 * view : box.scrollTop <= view))
                return 'earlier';
            return box.hasLater && isFree('later') && box.scrollHeight - box.scrollTop - view <= view ? 'later' : null;
        };
        // Each time there's less left to draw, so it ends.
        let way = next();
        while (way !== null && this.growChat(stream, key, way, isNew).length > 0)
            way = next();
    }
    /** Adds messages to the chat that's there: what the owner sees, selects or has the keyboard on stays as it is. */
    private growChat(stream: HTMLElement, key: string, way: 'earlier' | 'later', isNew = false): HTMLElement[] {
        const column = stream.querySelector<HTMLElement>('.chat-column');
        if (!column)
            return [];
        // They aren't news, so a screen reader doesn't read them out. In a page just drawn nothing is, and it's to say what comes next.
        if (!isNew) {
            stream.setAttribute('aria-live', 'off');
            window.clearTimeout(this.quietTimer);
            this.quietTimer = window.setTimeout(() => stream.setAttribute('aria-live', 'polite'), 1000);
        }
        const rows = growChat(this, column, way);
        this.showChatPlace(this.chatPlaces.look(key, chatBox(stream)));
        return rows;
    }
    /** Lays a call that's on out for the width its page has, unless it's over what covers that. */
    private layCall(): void {
        const main = this.root.querySelector<HTMLElement>('.main-region');
        const note = main?.querySelector<HTMLElement>(':scope > .call-on');
        if (!main || !note)
            return;
        const form = callForm({ width: innerWidth, height: innerHeight, room: main.clientWidth, isChat: main.querySelector(':scope > .chat-view') !== null });
        main.dataset['call'] = form;
        note.dataset['form'] = form;
        reachWords(note);
    }
    /** The chat in sight was scrolled, or given another size: at once for a draft, since two in one frame can come out even. */
    private readonly lookAtChat = (): void => {
        const stream = this.placeChat();
        const key = stream?.dataset['scroll'];
        if (stream && key)
            this.fillChat(stream, key);
    };
    /**
     * Before the message box grows for what's typed. The browser may have put a shorter chat at its new end since it was
     * last looked at; with a taller box it wouldn't stand there any more, and that would be taken for the owner scrolling up (#1438).
     */
    private readonly beforeInput = (): void => { this.placeChat(); };
    /** Keeps where the owner is in the chat in sight. */
    private placeChat(): HTMLElement | null {
        const stream = this.root.querySelector<HTMLElement>('.chat-scroll');
        const key = stream?.dataset['scroll'];
        if (stream && key && !this.isLeaving)
            this.showChatPlace(this.chatPlaces.look(key, chatBox(stream)));
        return stream;
    }
    /** Tells the words of the chat in sight from any it had before. */
    private said(): string {
        const all = this.messagesInSight();
        const last = all.at(-1);
        return `${all.length} ${last?.id ?? ''} ${last && 'text' in last ? last.text.length : 0}`;
    }
    private showChatPlace(isNear: boolean): void {
        const jump = this.root.querySelector<HTMLElement>('.jump-to-latest');
        if (!jump)
            return;
        if (isNear)
            handKeyboardOn(jump);
        jump.hidden = isNear;
    }
    private onResize = (): void => {
        const width = window.innerWidth;
        const resized = width !== this.lastViewportWidth || window.innerHeight !== this.lastViewportHeight;
        this.lookAtChat();
        let changed = false;
        if (width <= 800 && this.lastViewportWidth > 800) {
            this.ui.navOpen = false;
            changed = true;
        }
        if (width <= 1100 && this.lastViewportWidth > 1100) {
            this.ui.contextOpen = false;
            changed = true;
        }
        this.lastViewportWidth = width;
        this.lastViewportHeight = window.innerHeight;
        if (changed || resized)
            this.render();
    };
    /** Esc stops an answer being read out, before anything else it would close, but for a dialog or a menu. */
    private onStopSpeaking = (event: KeyboardEvent): void => {
        const call = this.call?.current();
        if (event.key !== 'Escape' || event.isComposing || call?.kind !== 'on' || call.phase !== 'speaking' || document.querySelector('dialog:modal, details.menu[open]') !== null)
            return;
        event.preventDefault();
        event.stopPropagation();
        this.call?.hush();
    };
    private onKeyboard = (event: KeyboardEvent): void => {
        if (event.isComposing || event.repeat || event.defaultPrevented)
            return;
        if (event.key === 'Escape' && event.composedPath().some(node => node instanceof HTMLDialogElement))
            return;
        if (event.key === 'Escape' && this.ui.route === 'chat' && this.ui.navOpen && !this.dock.isOpen && !document.querySelector('dialog:modal, details.menu[open]')) {
            const active = document.activeElement;
            if (!this.state.settings.keepChatPanelVisible || innerWidth <= 800 || active?.closest('.navigation-panel, .conversation-location')) {
                event.preventDefault();
                setChatNavigationOpen(this, false, true);
                return;
            }
        }
        if ((event.ctrlKey || event.metaKey) && [',', '/', 'd'].includes(event.key.toLowerCase())) {
            if (event.key.toLowerCase() === 'd' && !event.shiftKey)
                return;
            event.preventDefault();
            if (event.key === ',') {
                if (!document.querySelector('.settings-dialog'))
                    this.openSettings();
            }
            else if (event.key === '/') {
                if (!document.querySelector('.shortcuts-dialog'))
                    openShortcuts(this);
            }
            else {
                if (this.state.mode !== 'live') {
                    this.dialogs.closeAll();
                    this.openScenarios();
                }
            }
            return;
        }
        if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
            event.preventDefault();
            this.openSearch();
        }
        if (event.altKey && /^[1-7]$/.test(event.key)) {
            const area = primaryAreas[Number(event.key) - 1];
            if (area) {
                event.preventDefault();
                this.dialogs.closeAll();
                this.artifactOrigin = null;
                this.dock.close();
                this.navigate(area.route);
            }
        }
    };
    private closeMenus = (event: MouseEvent): void => {
        for (const menu of document.querySelectorAll<HTMLDetailsElement>('details.menu[open]'))
            if (event.target instanceof Node && !menu.contains(event.target))
                menu.open = false;
    };
    private download(payload: DownloadPayload): void {
        const generated = payload.text !== null;
        const url = generated ? URL.createObjectURL(new Blob([payload.text ?? ''], { type: payload.mime })) : payload.asset;
        if (!url) {
            this.toast('There is no downloadable file for this artifact.', true);
            return;
        }
        const link = h('a', { href: url, download: payload.filename });
        document.body.append(link);
        link.click();
        link.remove();
        if (generated)
            window.setTimeout(() => URL.revokeObjectURL(url), 5000);
    }
    private beforeUnload = (event: BeforeUnloadEvent): void => {
        if (this.approvals.pending().length > 0 || this.delivery.hasUnsent || this.delivery.hasDrafts || this.ui.fileImports.size > 0 || this.ui.preparingChats.size > 0 || this.tray?.holds === true || holdsUnsent(this) || hasUnsavedNotes(this)) {
            event.preventDefault();
            event.returnValue = '';
        }
    };
    dispose(): void {
        this.ended = true;
        this.contentLoading.dispose();
        this.delivery.dispose();
        this.approvals.dispose();
        this.frame.cancel();
        window.clearTimeout(this.quietTimer);
        this.stopPresses();
        window.removeEventListener('focus', this.onFocus);
        window.removeEventListener('beforeunload', this.beforeUnload);
        this.chatSize?.disconnect();
        this.callSize?.disconnect();
        endRing(this);
        this.disposeTooltips();
        this.disposeMenus();
        this.dock.dispose();
        disposeIconMotion(this.root);
        this.colorScheme.removeEventListener('change', this.render);
        document.removeEventListener('visibilitychange', this.acknowledgeVisible);
        window.removeEventListener('focus', this.acknowledgeVisible);
        this.stopReading();
        this.unsubscribe();
        this.adapter.dispose();
        window.removeEventListener('hashchange', this.readLocation);
        window.removeEventListener('popstate', this.readLocation);
        window.removeEventListener('resize', this.onResize);
        this.root.removeEventListener('input', this.beforeInput, true);
        this.root.removeEventListener('input', this.lookAtChat);
        window.removeEventListener('keydown', this.onKeyboard);
        window.removeEventListener('keydown', this.onStopSpeaking, true);
        this.callRoot.remove();
        this.waiting.root.remove();
        this.modelSaid.remove();
        document.removeEventListener('click', this.closeMenus);
        this.dialogs.closeAll(true);
    }
}
