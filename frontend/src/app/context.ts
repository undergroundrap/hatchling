import type { ContentLoading } from './content-loading.js';
import type { CodePort } from '../session/codes.js';
import type { CallPort } from '../session/call.js';
import type { InboxPort } from '../session/inbox.js';
import type { FileTray } from '../features/chat/file-tray.js';
import type { AgentFilesPort } from '../session/agent-files.js';
import type { AttentionPort } from '../session/attention.js';
import type { ScheduleEditPort } from '../session/schedule-edit.js';
import type { ConversationPort } from '../session/conversations.js';
import type { UsagePort } from '../session/usage.js';
import type { ModelPort } from '../session/model.js';
import type { SetupPort } from '../session/setup.js';
import type { FeedPort } from '../session/feed.js';
import type { IdeasPort } from '../session/ideas.js';
import type { ReviewPort } from '../session/review.js';
import type { BlockedSitesPort } from '../session/blocked-sites.js';
import type { RunsPort } from '../session/runs.js';
import type { MemoryDetailsPort, MemoryKind } from '../session/memory.js';
import type { GoalsPort } from '../session/goals.js';
import type { ApprovalReview } from '../features/approvals/review.js';
import type { ChatDelivery } from '../features/chat/delivery.js';
import type { AppState, ArtifactFormat, Command, CommandResult, DeepReadonly, ProtocolAdapter } from '../protocol/models.js';
import type { ArtifactDock } from '../components/dock.js';
import type { DialogManager } from '../components/dialog.js';
export type Route = 'chat' | 'search' | 'feed' | 'ideas' | 'goals' | 'library' | 'browser' | 'memory' | 'schedule' | 'notifications' | 'published' | 'setup';
export type LibraryFilter = 'all' | 'documents' | 'web' | 'images' | 'videos' | 'audio' | 'system' | 'trash' | 'inbox';
export type ContextTab = 'activity' | 'approvals' | 'schedule' | 'identity';
export interface UiState {
    sideChatsOpen: boolean;
    connectorChatsOpen: boolean;
    fileImports: Map<string, {
        id: string;
        chatId: string;
        file: File;
        phase: 'reading' | 'failed';
        error: string;
    }>;
    preparingChats: Set<string>;
    navigationWidth: number;
    route: Route;
    chatId: string;
    /** The message the owner was brought to, until they say something or open another: drawn marked, and able to have the keyboard. */
    shownMessage?: string;
    libraryFilter: LibraryFilter;
    search: string;
    navSearch: string;
    draft: string;
    navOpen: boolean;
    pageNavOpen: boolean;
    lastMotionRoute: Route | null;
    contextOpen: boolean;
    contextTab: ContextTab;
    contextScroll: Map<ContextTab, number>;
    recentChatIds: string[];
    libraryLayout: 'grid' | 'list';
    librarySort: 'opened' | 'created' | 'title';
    selectionMode: boolean;
    selectedArtifacts: Set<string>;
    goalFilter: 'active' | 'closed';
    goalExamples: boolean;
    ideaExamples: boolean;
    feedPromptOpen: boolean;
    systemSort: 'asc' | 'desc';
    ideaFilter: 'suggested' | 'active' | 'dismissed';
    memoryFilter: 'profile' | 'people' | 'memory' | 'preferences' | 'logs';
    /** Connected to Hatchling, which kept memories the Memory page shows (WO-057). */
    keptFilter: 'all' | MemoryKind | 'none' | 'automatic';
    scheduleFilter: 'all' | 'time' | 'hook';
    showArchived: boolean;
    attachmentNames: string[];
    systemFolder: string;
    systemExpanded: Set<string>;
    systemSelected: string;
    publicationId: string;
}
export interface AppContext {
    readonly adapter: ProtocolAdapter;
    /** Where a one-time code goes, when the app is connected to Hatchling (WO-030). */
    readonly codes: CodePort | undefined;
    /** Calling the agent (WO-049): live installs alone. */
    readonly call: CallPort | undefined;
    /** Files the owner gives the agent (WO-041): live installs alone. */
    readonly inbox: InboxPort | undefined;
    /** The files beside a message, which go with it: where a file can be given to the agent. */
    readonly tray: FileTray | undefined;
    /** Files the agent gave the owner, in Hatchling's Library: live installs only. */
    readonly agentFiles: AgentFilesPort | undefined;
    /** Where a new conversation is started, when the app is connected to Hatchling (WO-026). */
    readonly conversations: ConversationPort | undefined;
    /** The model usage the broker counted, when the app is connected to Hatchling. */
    readonly usage: UsagePort | undefined;
    /** The model Hatchling uses, chosen by the owner, when the app is connected to Hatchling. */
    readonly model: ModelPort | undefined;
    readonly setup: SetupPort | undefined;
    /** Where a goal is closed as reached or set aside, when the app is connected to Hatchling. */
    readonly goals: GoalsPort | undefined;
    /** The owner's Feed page: its prompt and time, when the app is connected to Hatchling. */
    readonly feed: FeedPort | undefined;
    /** The owner's Ideas page: asking for ideas now, when the app is connected to Hatchling. */
    readonly ideas: IdeasPort | undefined;
    /** What background work may not apply on its own, for the owner to decide, when the app is connected to Hatchling. */
    readonly review: ReviewPort | undefined;
    /** The sites the owner blocked for good (WO-077): live installs alone. */
    readonly blocks: BlockedSitesPort | undefined;
    /** What each run's model saw (WO-060): the live app's alone. */
    readonly runs: RunsPort | undefined;
    /** Each kept memory's details, and confirming one, when the app is connected to Hatchling. */
    readonly memoryDetails: MemoryDetailsPort | undefined;
    /** Scheduled work that needs the owner, when the app is connected to Hatchling. */
    readonly attention: AttentionPort | undefined;
    /** Changing a schedule the owner wrote, when the app is connected to Hatchling. */
    readonly scheduleEdits: ScheduleEditPort | undefined;
    readonly delivery: ChatDelivery;
    readonly contentLoading: ContentLoading;
    readonly approvals: ApprovalReview;
    readonly state: DeepReadonly<AppState>;
    readonly ui: UiState;
    readonly dialogs: DialogManager;
    readonly dock: ArtifactDock;
    render(): void;
    navigate(route: Route, detail?: string): void;
    run(command: Command, silent?: boolean): Promise<CommandResult>;
    toast(message: string, error?: boolean): void;
    /** The owner opens or closes the look `look` in the chat in sight, which changes its length: what they're looking at stays where it is. */
    stayInChat(look: string): void;
    /** Marks the message `id` of the chat in sight as the one the owner is brought to, and gives its row; none when the chat hasn't it. */
    showMessage(id: string): HTMLElement | null;
    /** The owner says something in the chat in sight: it goes on at its end, whatever held it. */
    endOfChat(): void;
    openSettings(tab?: string): void;
    openArtifact(id: string): void;
    openMemoryDocument(id: string): void;
    openThread(id: string): void;
    openBrowser(id: string): void;
    prefillComposer(text: string): void;
    saveComposer(): void;
    completeQueuedDraft(chatId: string, text: string, attachments: readonly string[]): void;
    stageAttachment(chatId: string, id: string): void;
    recoverComposer(chatId: string, text: string, attachments: readonly string[]): void;
    openScenarios(): void;
    openSearch(): void;
    createArtifact(format?: ArtifactFormat): void;
}
