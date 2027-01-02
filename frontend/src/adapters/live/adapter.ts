// The live ProtocolAdapter: the existing chat, activity,
// approval, artifact and browser views, and the agent's status, fed by the
// broker through the frontend protocol.
//
// The snapshot holds only what the broker has said. Every collection the
// protocol does not carry yet (goals, devices, ...) is empty,
// never seeded with sample data, and the commands that would act on them are
// refused with a sentence instead of simulated. The agent's status is the one
// it last reported, never inferred. Display preferences (theme, accent, size,
// panel) stay in the app.
import type { AppState, Command, CommandResult, DeepReadonly, ProtocolAdapter, Settings } from '../../protocol/models.js';
import { keepPreferences, rememberedPreferences } from './preferences.js';
import { ActivityBook } from './activity.js';
import { LiveApprovals } from './approvals.js';
import { BACK, ChatBook, FORGET, GOING, KEEP } from './chat.js';
import { MAIN_CHAT, appChat, wireChat } from './chat-id.js';
import { LiveClient, askTheHost } from './client.js';
import type { Refusal, UiTransport } from './client.js';
import type { UiEvent } from './protocol/generated.js';
import { LiveProfiles } from './profiles.js';
import { LiveSignIns } from './sign-ins.js';
import type { CodePort } from '../../session/codes.js';
import type { AttentionPort } from '../../session/attention.js';
import type { KeptListsPort } from '../../session/kept-lists.js';
import type { ScheduleEditPort } from '../../session/schedule-edit.js';
import type { ConversationPort } from '../../session/conversations.js';
import type { MissedRun, SideChatsPort } from '../../session/side-chats.js';
import type { UsagePort } from '../../session/usage.js';
import type { SetupPort } from '../../session/setup.js';
import type { ModelPort } from '../../session/model.js';
import type { CallPort, CallSound } from '../../session/call.js';
import type { InboxPort } from '../../session/inbox.js';
import type { AgentFilesPort } from '../../session/agent-files.js';
import type { GoalsPort } from '../../session/goals.js';
import type { FeedPort } from '../../session/feed.js';
import type { IdeasPort } from '../../session/ideas.js';
import type { ReviewPort } from '../../session/review.js';
import type { SaidPort } from '../../session/said.js';
import type { BlockedSitesPort } from '../../session/blocked-sites.js';
import type { RunsPort } from '../../session/runs.js';
import type { HappeningsPort } from '../../session/happenings.js';
import type { MemoryDetailsPort } from '../../session/memory.js';
import { LiveChatSession } from './session.js';
import { ScheduleEdits } from './schedule-edit.js';
import { LiveSchedules, letsGoOfNotes } from './schedules.js';
import { LiveUsage } from './usage.js';
import { LiveSetup } from './setup.js';
import { LiveModel } from './model.js';
import { LiveCall } from './call.js';
import { LiveInbox } from './inbox.js';
import { LiveAgentFiles } from './agent-files.js';
import { LiveGoals } from './goals.js';
import { LiveFeed } from './feed.js';
import { LiveHappenings } from './happenings.js';
import { LiveIdeas } from './ideas.js';
import { LiveMemory } from './memory.js';
import { LiveReview } from './review.js';
import { LiveSaid } from './said.js';
import { LiveRuns } from './runs.js';
import { LiveCovered } from './covered.js';
import { LiveSideChats } from './side-chats.js';
import { LiveSites } from './sites.js';
import { LiveSkills } from './skills.js';
import { Surfaces } from './surfaces.js';
/** When the daily post is written, until the owner picks a time. */
const DIGEST_TIME = '08:30';
const SETTINGS: Settings = { interfaceSize: 'comfortable', theme: 'dark', accent: 'white', avatarAccent: '#a78c57', keepChatPanelVisible: true, language: 'English', name: 'hatchling', vibe: '', feedPrompt: '', captchaStanding: false, telemetry: false, quietStart: '22:00', quietEnd: '08:00', digestTime: '08:30', dailyAllowance: 0, allowlist: [] };
const NOT_YET = 'Hatchling cannot do this from the app yet.';
/** Why the broker didn't start a new conversation: the agent still has the last one. */
const NOT_STARTED: Readonly<Record<Refusal, string>> = {
    not_connected: 'Hatchling is not connected to its broker, so the agent still has the last conversation.',
    bad_request: 'Hatchling has no such conversation, so nothing changed.',
    unavailable: 'Hatchling cannot start a new conversation right now, so the agent still has the last one.',
    not_granted: 'This connection may not start a new conversation, so the agent still has the last one.',
};
/** What's added when what the owner wrote was to go with it. */
const NOT_FORGOTTEN = 'What you wrote in it may still be kept: look under What you’ve said, on your Memory page.';
const NOT_STOPPED: Readonly<Record<Refusal, string>> = {
    not_connected: 'Hatchling is not connected to its broker, so the agent is still working.',
    bad_request: 'Hatchling has no such conversation, so nothing was stopped.',
    unavailable: 'Hatchling cannot stop the agent right now, so it is still working.',
    not_granted: 'This connection may not stop the agent, so it is still working.',
};
const NOT_GOING: Readonly<Record<Refusal, string>> = {
    not_connected: 'Hatchling is not connected to its broker, so the agent was not asked to keep going.',
    bad_request: 'Hatchling has no such conversation, so nothing was asked.',
    unavailable: 'Hatchling cannot take a message right now, so the agent was not asked to keep going.',
    not_granted: 'This connection may not ask the agent to keep going.',
};
/** The most characters a downloaded note holds: a file made on this device. */
export const MAX_DOWNLOAD_CHARS = 4 * 1024 * 1024;
/**
 * A note downloaded as Markdown, as the demo saves one (WO-059): made on
 * this device, and nothing is sent to Hatchling.
 */
export function downloaded(title: string, body: string): CommandResult {
    if (!title.trim() || body.length > MAX_DOWNLOAD_CHARS)
        return { ok: false, message: 'This note can’t be downloaded.' };
    return { ok: true, message: 'Downloaded. Nothing was sent.', download: { filename: `${title.replace(/[^a-z0-9.-]/giu, '-').slice(0, 100)}.md`, mime: 'text/markdown', text: body, asset: null } };
}
export class LiveAdapter implements ProtocolAdapter {
    readonly mode = 'live';
    readonly chatSession: LiveChatSession;
    readonly taskApprovals: LiveApprovals;
    readonly #client: LiveClient;
    readonly #activity = new ActivityBook();
    readonly #sides: LiveSideChats;
    /** The owner's side chats (WO-078): what's known of them. Opening, renaming and deleting one are Commands. */
    readonly sideChats: SideChatsPort;
    readonly #chats: ChatBook;
    readonly #surfaces: Surfaces;
    readonly #sites: LiveSites;
    /** The sites the owner blocked for good (WO-077): read, never a Command. */
    readonly blocks: BlockedSitesPort;
    readonly #skills: LiveSkills;
    readonly #covered: LiveCovered;
    readonly #profiles: LiveProfiles;
    readonly #schedules: LiveSchedules;
    /** Where the Settings form sends a sign-in to keep: straight to the broker, never as a Command. */
    readonly signIns: LiveSignIns;
    /** Where the browser view sends a one-time code: straight to the broker, never as a Command. */
    readonly codes: CodePort;
    /** Where the chat's header starts a new conversation: straight to the broker, never as a Command. */
    readonly conversations: ConversationPort;
    /** The model usage the broker counted: read, never a Command. */
    readonly usage: UsagePort;
    readonly #usage: LiveUsage;
    /** The model Hatchling uses, and the ones its server has: chosen straight with the broker, never as a Command. */
    readonly model: ModelPort;
    /** What's set up on this machine: read, never a Command. */
    readonly setup: SetupPort;
    /** Where a goal is closed as reached or set aside: straight to the broker, never as a Command. */
    readonly goals: GoalsPort;
    readonly #goals: LiveGoals;
    readonly #memory: LiveMemory;
    /** Each kept memory's details, and confirming one: straight to the broker, never as a Command. */
    readonly memoryDetails: MemoryDetailsPort;
    readonly #said: LiveSaid;
    /** What the owner wrote in earlier conversations (WO-081): straight to the broker, never as a Command. */
    readonly whatYouSaid: SaidPort;
    /** What background work may not apply on its own, waiting on the Memory page: straight to the broker, never as a Command. */
    readonly review: ReviewPort;
    readonly #review: LiveReview;
    readonly runs: RunsPort;
    /** The owner's Feed page: its prompt, its time, and what was written. */
    readonly feed: FeedPort;
    readonly #feed: LiveFeed;
    /** The owner's Ideas page: what the agent suggested, and asking for more. */
    readonly ideas: IdeasPort;
    readonly #ideas: LiveIdeas;
    /** What happened while the owner was away: read only, never a Command. */
    readonly happenings: HappeningsPort;
    readonly #happenings: LiveHappenings;
    /** Scheduled work that needs the owner: straight to the broker, never as a Command. */
    readonly attention: AttentionPort;
    /** Changing a schedule the owner wrote: straight to the broker, never as a Command (WO-076). */
    readonly scheduleEdits: ScheduleEditPort;
    readonly keptLists: KeptListsPort;
    /** Files the owner gives the agent: straight to the broker in parts, never as a Command (WO-041). */
    readonly inbox: InboxPort;
    /** A call with the agent: straight to the broker, never as a Command (WO-049). */
    readonly call: CallPort;
    readonly #inbox: LiveInbox;
    /** What was told of files known as given: that each waits, to say in the chat where it does. */
    readonly #retold = new Map<string, () => void>();
    readonly agentFiles: AgentFilesPort;
    readonly #agentFiles: LiveAgentFiles;
    readonly #listeners = new Set<() => void>();
    #settings: Settings = { ...SETTINGS, ...rememberedPreferences() };
    #isOpen = false;
    #clock = '';
    #revision = 0;
    #serial = 0;
    /** The offers about a memory the owner chose something of that isn't answered yet. */
    readonly #choosing = new Set<string>();
    #snapshot: AppState;
    /**
     * Connects at once. `name` is how this app introduces itself in the broker's
     * log; `token` is the UI token the page was given, when there is one; `sound`
     * the microphone and loudspeaker, when the page has any.
     */
    constructor(transport: UiTransport, name = 'hatchling-frontend', token?: string, sound?: CallSound) {
        this.#client = new LiveClient(transport, name, event => this.#observe(event), token, () => askTheHost().then(state => state === 'locked'));
        this.#surfaces = new Surfaces(this.#client, () => this.#publish(), () => `live-command-${++this.#serial}`);
        this.#sides = new LiveSideChats(this.#client, () => this.#publish(), () => `live-command-${++this.#serial}`, only => this.#letGo(only));
        const [sides, { work }] = [this.#sides, this.#surfaces];
        this.sideChats = { list: () => sides.list(), refresh: () => sides.refresh(), mayHave: chatId => sides.mayHave(chatId), turn: chatId => work.turn(chatId), waitsFor: chatId => work.waitsFor(chatId), missed: chatId => this.#missed(chatId), stop: chatId => this.#stop(chatId), gone: () => sides.gone(), sharing: chatId => sides.sharing(chatId), schedules: chatId => sides.schedules(chatId), remove: (chatId, cancel) => this.#removeChat(chatId, cancel), open: (title, memory) => sides.open(title, memory), share: (chatId, memory, uses) => sides.share(chatId, memory, uses), isUnsure: chatId => sides.isUnsure(chatId), uses: chatId => sides.uses(chatId), usedBy: chatId => sides.usedBy(chatId), usedOthers: chatId => sides.usedOthers(chatId), called: chatId => sides.called(chatId) };
        this.#chats = new ChatBook(sides);
        this.taskApprovals = new LiveApprovals(this.#client, () => `live-command-${++this.#serial}`);
        this.#sites = new LiveSites(this.#client, () => this.#publish(), () => `live-command-${++this.#serial}`);
        const sites = this.#sites;
        this.blocks = { blocked: () => sites.blocked(), refresh: () => sites.refreshBlocked() };
        this.#skills = new LiveSkills(this.#client, () => this.#publish(), () => `live-command-${++this.#serial}`);
        this.#covered = new LiveCovered(this.#client, () => this.#publish(), () => `live-command-${++this.#serial}`);
        this.#profiles = new LiveProfiles(this.#client, () => this.#publish(), () => `live-command-${++this.#serial}`);
        const keptLists = { 'skills': this.#skills, 'sites': this.#sites, 'signed-in': this.#profiles };
        this.keptLists = { listed: list => keptLists[list].listed(), retry: list => keptLists[list].refresh().then(() => keptLists[list].listed() !== 'failed') };
        this.#schedules = new LiveSchedules(this.#client, () => this.#publish(), () => `live-command-${++this.#serial}`);
        this.attention = this.#schedules;
        this.#client.onAnswered((action, result) => {
            if (letsGoOfNotes(action, result))
                void this.#schedules.notesGone();
        });
        this.scheduleEdits = new ScheduleEdits(this.#client, this.#schedules, () => `live-command-${++this.#serial}`);
        this.signIns = new LiveSignIns(this.#client, () => this.#publish(), () => `live-command-${++this.#serial}`);
        this.codes = { give: (sessionId, code) => this.#surfaces.giveCode(sessionId, code) };
        this.conversations = { start: (chatId, idea, forget) => this.#newConversation(chatId, idea, forget) };
        this.#usage = new LiveUsage(this.#client, () => this.#publish(), () => `live-command-${++this.#serial}`);
        this.usage = this.#usage;
        this.model = new LiveModel(this.#client, () => this.#publish(), () => `live-command-${++this.#serial}`);
        this.setup = new LiveSetup(this.#client, () => this.#publish(), () => `live-command-${++this.#serial}`, () => { void this.#schedules.refresh(); });
        this.#goals = new LiveGoals(this.#client, () => this.#publish(), () => `live-command-${++this.#serial}`);
        this.goals = this.#goals;
        this.#feed = new LiveFeed(this.#client, this.#schedules, () => this.#publish(), () => `live-command-${++this.#serial}`);
        this.feed = this.#feed;
        this.#ideas = new LiveIdeas(this.#client, this.#schedules, () => this.#publish(), () => `live-command-${++this.#serial}`, this.#chats);
        this.ideas = this.#ideas;
        this.#said = new LiveSaid(this.#client, () => this.#publish(), () => `live-command-${++this.#serial}`, undefined, undefined, () => sides.chats().map(({ chat_id: id, title }) => ({ id, title })));
        this.whatYouSaid = this.#said;
        this.#memory = new LiveMemory(this.#client, () => this.#publish(), () => `live-command-${++this.#serial}`, undefined, this.#said, () => void this.#review.refresh());
        this.memoryDetails = this.#memory;
        this.#review = new LiveReview(this.#client, () => this.#publish(), () => `live-command-${++this.#serial}`);
        this.review = this.#review;
        this.runs = new LiveRuns(this.#client, threadId => this.#activity.cellOf(threadId), () => this.#publish(), () => `live-command-${++this.#serial}`);
        this.#inbox = new LiveInbox(this.#client, () => this.#inboxChanged(), () => `live-command-${++this.#serial}`);
        this.#inbox.mayWork = () => work.mayWork(MAIN_CHAT);
        this.inbox = this.#inbox;
        this.call = new LiveCall(this.#client, () => this.#publish(), () => `live-command-${++this.#serial}`, sound);
        this.#agentFiles = new LiveAgentFiles(this.#client, () => this.#publish(), () => `live-command-${++this.#serial}`, { runs: { of: id => this.#chats.runOf(id), shown: () => this.#chats.runsShown() } });
        this.agentFiles = this.#agentFiles;
        this.#happenings = new LiveHappenings({ hasChat: chatId => this.#chats.has(chatId), files: () => this.#agentFiles.current(), feed: () => this.#feed.current(), posts: () => this.#feed.kept(), summaries: () => this.#schedules.summaries(), named: () => this.#schedules.named(), fresh: () => ({ said: this.#client.caughtUp() && sides.fresh(), files: this.#agentFiles.fresh(), feed: this.#feed.fresh() }), hasKept: () => this.#client.hasKept() });
        this.happenings = this.#happenings;
        this.chatSession = new LiveChatSession(this.#client, this.#chats, artifactId => this.#surfaces.shelf.latest(artifactId));
        this.#snapshot = this.#build();
        // Registered first, so the snapshot is current before any view hears of a change.
        this.#client.subscribe(() => {
            const isOpen = this.#client.connection().kind === 'ready';
            if (isOpen && !this.#isOpen)
                work.reopened();
            if (!isOpen && this.#isOpen)
                this.#surfaces.desk.lost();
            this.#isOpen = isOpen;
            this.#publish();
        });
        this.#client.connect();
    }
    getSnapshot(): DeepReadonly<AppState> {
        return this.#snapshot;
    }
    subscribe(listener: () => void): () => void {
        this.#listeners.add(listener);
        return () => { this.#listeners.delete(listener); };
    }
    async execute(command: Command): Promise<CommandResult> {
        switch (command.type) {
            case 'chat.send': {
                const outcome = await this.chatSession.send({ id: `live-command-${++this.#serial}`, command });
                if (outcome.state !== 'accepted')
                    return { ok: false, message: outcome.detail };
                return outcome.messageId === null ? { ok: true, message: 'Sent.' } : { ok: true, message: 'Sent.', id: outcome.messageId };
            }
            case 'chat.attach': {
                const outcome = await this.chatSession.send({ id: `live-command-${++this.#serial}`, command });
                return outcome.state === 'accepted' ? { ok: true, message: 'Sent.' } : { ok: false, message: outcome.detail };
            }
            case 'chat.read':
                if (this.#chats.read(command.id))
                    this.#publish();
                return { ok: true, message: 'Read.' };
            case 'chat.create':
                return this.#sides.open(command.title);
            case 'chat.rename':
                return this.#sides.rename(command.id, command.title);
            case 'chat.delete':
                return this.#sides.delete(command.id);
            case 'artifact.open':
                return this.#surfaces.open(command.id);
            case 'artifact.download':
                return this.#surfaces.download(command.id);
            case 'artifact.publish':
                return this.#surfaces.share(command.id, command.approvedVersion);
            case 'artifact.import':
                return this.#surfaces.save(command.title, command.format, command.content, command.dataUrl);
            case 'browser.takeover':
                return this.#surfaces.take(command.id);
            case 'browser.resume':
                return this.#surfaces.giveBack(command.id);
            case 'browser.cancel':
                return this.#surfaces.stop(command.id);
            case 'browser.click':
                return this.#surfaces.input(command.id, { input: 'click', x: command.x, y: command.y });
            case 'browser.input':
                return this.#surfaces.input(command.id, { input: 'type', text: command.text });
            case 'browser.key':
                return this.#surfaces.input(command.id, { input: 'key', key: command.key });
            case 'browser.scroll':
                return this.#surfaces.input(command.id, { input: 'scroll', down: command.down });
            case 'browser.keep-signed-in':
                return this.#keepSignedIn(command.id);
            case 'skill.enable':
                return this.#skills.enable(command.name, command.digest);
            case 'skill.disable':
                return this.#skills.disable(command.name);
            case 'profile.sign-out':
                return this.#profiles.signOut(command.id);
            case 'profile.delete':
                return this.#profiles.delete(command.id);
            case 'sign-in.delete':
                return this.signIns.delete(command.id);
            case 'browser.decline-code':
                return this.#surfaces.declineCode(command.id);
            case 'settings.theme':
                return this.#prefer({ theme: command.value });
            case 'settings.accent':
                return this.#prefer({ accent: command.value });
            case 'settings.interface-size':
                return this.#prefer({ interfaceSize: command.value });
            case 'settings.chat-panel':
                return this.#prefer({ keepChatPanelVisible: command.value });
            case 'permission.website':
                // The broker adds a site only from the owner's standing yes on its request.
                if (command.policy === 'allow')
                    return { ok: false, message: "Allow a site from the agent's request for it, with Allow for 24 hours or Allow always." };
                if (command.policy === 'block')
                    return this.#sites.block(command.host);
                // What's allowed is listed by its address, and what's blocked by its host.
                return command.host.includes('://') ? this.#sites.revoke(command.host) : this.#sites.unblock(command.host);
            case 'job.create':
                return command.kind === 'time'
                    ? this.#schedules.create(command.title, command.schedule)
                    : { ok: false, message: 'Hatchling can’t watch a connected source from the app yet. Schedule it at a time instead.' };
            case 'job.delete':
                return this.#schedules.cancel(command.id);
            case 'goal.create':
                return this.#goals.create(command.title, command.description, command.category);
            case 'goal.update':
                return this.#goals.update(command.id, command.title, command.description);
            case 'goal.close':
                return { ok: false, message: 'Say whether it was reached or set aside: close it from its checkbox.' };
            case 'goal.reopen':
                return { ok: false, message: 'A closed goal stays closed in Hatchling. Set it again as a new goal.' };
            case 'feed.generate':
                return this.#feed.writeNow();
            case 'feed.prompt': {
                const state = this.#feed.current();
                return this.#feed.save(command.text, state.kind === 'read' && state.setup !== null ? state.setup.time : DIGEST_TIME);
            }
            case 'message.choose':
                return this.#choose(command.id, command.option);
            case 'idea.activate':
                return this.#ideas.act(command.id, 'start');
            case 'idea.dismiss':
                return this.#ideas.act(command.id, 'dismiss');
            case 'idea.restore':
                return this.#ideas.act(command.id, 'restore');
            case 'idea.edit':
                return { ok: false, message: 'An idea is Hatchling’s words. Start it, and change what it says in your chat box before you send it.' };
            case 'feed.react':
                return { ok: false, message: 'Reactions aren’t kept yet. Discuss a post to tell Hatchling what you think.' };
            case 'support.download':
                return downloaded(command.title, command.body);
            case 'memory.delete':
                return this.#memory.forget(command.id);
            case 'memory.save':
                return { ok: false, message: 'Tell the agent in the chat: it asks to remember it, and you approve its words.' };
            case 'job.update':
                return { ok: false, message: 'Only you change a schedule, on the Schedule page: open its menu, then Edit schedule.' };
            case 'job.toggle':
            case 'job.run':
                return { ok: false, message: 'A schedule can’t be paused or run early yet. Remove it to stop it.' };
            case 'turn.interrupt':
                return this.#stop(MAIN_CHAT);
            case 'demo.scenario':
            case 'demo.advance':
            case 'demo.reset':
                return { ok: false, message: 'Sample scenarios are not available when the app is connected to Hatchling.' };
            default:
                return { ok: false, message: NOT_YET };
        }
    }
    dispose(): void {
        this.call.end();
        this.#client.dispose();
        this.#listeners.clear();
    }
    /**
     * The owner chose what the chat offered: to have the agent carry on from
     * an answer that ran out of steps (#531); to keep what they asked in a run
     * that ran out of steps, as a card in their own words, which the broker
     * keeps only if it still offers it; to forget a memory Hatchling kept
     * automatically, by the id its notice gave (WO-057); or to bring back the
     * wish a newer one took the place of (WO-081). One about a memory pressed
     * again while the first press is on its way is the same choice: there's
     * nothing more to do, or to say.
     */
    async #choose(id: string, option: string): Promise<CommandResult> {
        if (this.#chats.forgettable(id) === undefined && this.#chats.bringable(id) === undefined)
            return this.#chose(id, option);
        if (this.#choosing.has(id))
            return { ok: true, message: '' };
        this.#choosing.add(id);
        try {
            return await this.#chose(id, option);
        }
        finally {
            this.#choosing.delete(id);
        }
    }
    async #chose(id: string, option: string): Promise<CommandResult> {
        const memory = this.#chats.forgettable(id);
        if (memory !== undefined && option === FORGET) {
            const forgot = await this.#memory.forget(memory);
            if (forgot.ok) {
                this.#chats.forgotten(memory);
                this.#publish();
            }
            return forgot;
        }
        const older = this.#chats.bringable(id);
        if (older !== undefined && option === BACK) {
            const brought = await this.#memory.restore(older);
            if (brought.ok) {
                this.#chats.broughtBack(older);
                this.#publish();
            }
            return brought;
        }
        const answer = this.#chats.continuable(id);
        if (answer !== undefined && option === GOING)
            return this.#keepGoing(answer);
        const run = this.#chats.keepable(id);
        if (run === undefined || option !== KEEP)
            return { ok: false, message: NOT_YET };
        const kept = await this.#ideas.keep(run);
        if (kept.ok) {
            this.#chats.kept(run);
            this.#publish();
        }
        return kept;
    }
    /**
     * Have the agent carry on from `answer` (WO-053): the broker sends "Keep
     * going." as the owner's message, and gives its run the record of what
     * the last one did. The offer is taken as it's pressed, so a second press
     * can't send a second message, and is back when the broker didn't take it.
     */
    async #keepGoing(answer: string): Promise<CommandResult> {
        const chatId = this.#chats.chatOf(answer);
        this.#chats.going(answer, true);
        this.#publish();
        const reply = await this.#client.request(`live-command-${++this.#serial}`, { action: 'keep_going', chat_id: wireChat(chatId) });
        if (reply.kind === 'answered' && reply.result.result === 'message_accepted')
            return { ok: true, message: 'Asked the agent to keep going.' };
        // Unanswered, it may have been sent: the offer stays taken, as the
        // chat shows the message if it was.
        if (reply.kind === 'unknown')
            return { ok: false, message: reply.detail };
        this.#chats.going(answer, false);
        if (reply.kind === 'answered' && reply.result.result === 'nothing_to_continue')
            this.#chats.settled(chatId);
        this.#publish();
        if (reply.kind === 'unsent')
            return { ok: false, message: reply.detail };
        if (reply.result.result === 'nothing_to_continue')
            return { ok: false, message: 'There’s nothing to carry on from now. Say what you want next.' };
        if (reply.result.result === 'refused')
            return { ok: false, message: NOT_GOING[reply.result.reason] };
        return { ok: false, message: 'Hatchling answered with something else, so it is not confirmed that the agent will keep going.' };
    }
    /** Start a new conversation: the agent is given nothing said before it. The broker's notice shows where. With `idea`, the broker knows which idea the conversation is for; with `forget`, it deletes what the owner wrote in the last one first (WO-081). */
    async #newConversation(chatId: string, idea?: string, forget = false): Promise<CommandResult> {
        const reply = await this.#client.request(`live-command-${++this.#serial}`, { action: 'new_conversation', chat_id: wireChat(chatId), ...(idea === undefined ? {} : { idea }), ...(forget ? { forget } : {}) });
        if (reply.kind !== 'answered')
            return { ok: false, message: reply.detail };
        const result = reply.result;
        if (result.result === 'conversation_started') {
            this.#chats.settled(chatId);
            this.#publish();
            // A new conversation in the main chat clears what the last gave and was removed.
            if (chatId === MAIN_CHAT)
                void this.#agentFiles.refresh();
            return { ok: true, message: 'New conversation started.' };
        }
        if (result.result === 'refused')
            return { ok: false, message: forget ? `${NOT_STARTED[result.reason]} ${NOT_FORGOTTEN}` : NOT_STARTED[result.reason] };
        return { ok: false, message: 'Hatchling answered with something else, so the new conversation is not confirmed.' };
    }
    /** What went on in a chat as the connection ended, and wasn't heard of since: once it's back, only when all that was kept is in. */
    #missed(chatId: string): MissedRun | null {
        const { work } = this.#surfaces;
        const isOpen = this.#client.connection().kind === 'ready';
        if (isOpen ? !work.isUnheard(chatId) : !work.mayWork(chatId))
            return null;
        return { waitedFor: work.waitedFor(chatId), at: !isOpen ? 'away' : this.#client.caughtUp() ? 'back' : 'catching up' };
    }
    /** Stop the run of the chat `chatId` (WO-051): its whole tree ends at once, nothing it says after is shown, and the broker's notice in the chat says so. */
    async #stop(chatId: string): Promise<CommandResult> {
        const reply = await this.#client.request(`live-command-${++this.#serial}`, { action: 'stop_run', chat_id: wireChat(chatId) });
        if (reply.kind !== 'answered')
            return { ok: false, message: reply.detail };
        const result = reply.result;
        if (result.result === 'run_stopped')
            return { ok: true, message: 'Stopped.' };
        if (result.result === 'nothing_to_stop') {
            const { work } = this.#surfaces;
            // Its end wasn't heard: what it did last isn't shown as going on again.
            if (work.isUnheard(chatId))
                this.#activity.status('idle', '', this.#clock, wireChat(chatId));
            work.nothingOn(chatId);
            this.#publish();
            return { ok: true, message: 'The agent had already finished.' };
        }
        if (result.result === 'refused')
            return { ok: false, message: NOT_STOPPED[result.reason] };
        return { ok: false, message: 'Hatchling answered with something else, so the stop is not confirmed.' };
    }
    /** Which side chats there are is known anew: what's kept of any other goes, as the owner deleted it. */
    #letGo(only?: string): void {
        for (const chatId of new Set([...this.#chats.known(), ...this.#surfaces.work.chats()])) {
            if (this.#chats.has(chatId) || (only !== undefined && chatId !== only))
                continue;
            this.#chats.forget(chatId);
            this.#surfaces.work.forget(chatId);
            this.#activity.forget(chatId);
            this.#usage.forget(chatId);
        }
    }
    /** Keep the sign-in of a browser the user drives; the list shows it once the broker has kept it. */
    async #keepSignedIn(sessionId: string): Promise<CommandResult> {
        const kept = await this.#surfaces.keepSignedIn(sessionId);
        if (kept.ok)
            await this.#profiles.refresh();
        return kept;
    }
    #prefer(change: Partial<Pick<Settings, 'theme' | 'accent' | 'interfaceSize' | 'keepChatPanelVisible'>>): CommandResult {
        this.#settings = { ...this.#settings, ...change };
        const { theme, accent, interfaceSize, keepChatPanelVisible } = this.#settings;
        const kept = keepPreferences({ theme, accent, interfaceSize, keepChatPanelVisible });
        this.#publish();
        return { ok: true, message: kept ? 'Saved.' : 'Changed for now: this browser isn’t keeping it.' };
    }
    /** Apply one event. Returns a sentence, having changed nothing, when it breaks the protocol's rules. */
    #observe(event: UiEvent): string | undefined {
        const body = event.body;
        const broken = this.#surfaces.observe(body, event.ts);
        if (broken !== undefined)
            return broken;
        this.#clock = event.ts;
        switch (body.kind) {
            case 'activity':
                this.#activity.apply(body.event);
                this.#covered.observe(body.event);
                this.#chats.trail(body.event);
                this.#usage.observeRun(body.event);
                this.#ideas.observeRun(body.event);
                this.#happenings.activity(body.event);
                return undefined;
            case 'chat_message':
                this.#chats.apply(body, event.ts, this.chatSession.caughtUp());
                if (body.author === 'user')
                    this.#inbox.told(body.chat_id, this.#surfaces.work.mayWork(appChat(body.chat_id)));
                this.#activity.chat(body, event.ts);
                this.#memory.observe(event);
                this.#said.observe(event);
                this.#usage.observe(body);
                this.#happenings.chat(body, event.ts);
                // Hatchling's own word follows what it did for the owner, a
                // schedule they approved among it: read the list again.
                // So may a memory that now waits on the Memory page (#776). A
                // read under way may have begun before it.
                if (body.author === 'system') {
                    void this.#schedules.refresh();
                    void this.#review.refresh();
                }
                return undefined;
            case 'attachment':
                this.#chats.attach(body, event.ts);
                return undefined;
            case 'confirmation':
            case 'confirmation_decided':
            case 'confirmation_closed':
                if (body.kind === 'confirmation')
                    this.#usage.observeAsked(body, event.ts);
                else
                    this.#usage.observeAnswered(body.confirmation_id, event.ts);
                this.taskApprovals.observe(event);
                this.#sites.observe(event);
                this.#memory.observe(event);
                return undefined;
            case 'schedule':
                this.#happenings.scheduled(body, event.ts, event.seq);
                // One started, or one is over.
                void this.#schedules.readRuns();
                // A run ended: the lists and the Feed page may have changed.
                if (body.outcome !== 'fired')
                    void this.#schedules.refresh().then(() => {
                        this.#feed.observe(body);
                        this.#ideas.observe(body);
                    });
                return undefined;
            case 'agent_step':
                this.#activity.step(body.tool ?? null, event.ts, body.loading ?? null, body.busy ?? false, body.chat_id ?? null);
                this.#usage.observeStep(body, event.ts);
                return undefined;
            case 'messages_joined':
                this.#activity.joined(body.count, event.ts, body.chat_id ?? null);
                return undefined;
            case 'file_in':
                this.#chats.fileIn(body, event.ts);
                this.#inbox.observe(body);
                return undefined;
            case 'file_held':
                // Told again, one that's in keeps what the chat says of it, unless the list has it: it waits again then.
                if (this.#inbox.given(body.message_id) === undefined)
                    this.#chats.fileHeld(body, event.ts);
                else if (body.state === 'waits')
                    this.#retold.set(body.message_id, () => this.#chats.fileHeld(body, event.ts));
                this.#inbox.observeHeld(body);
                return undefined;
            case 'file_offered':
                this.#chats.fileOffered(body, event.ts);
                this.#agentFiles.observe(body);
                return undefined;
            case 'file_withheld':
                this.#chats.fileWithheld(body, event.ts);
                return undefined;
            case 'folder_offered':
                this.#chats.folderOffered(body, event.ts);
                this.#agentFiles.observeFolder(body);
                return undefined;
            case 'library_changed':
                void this.#agentFiles.refresh();
                return undefined;
            case 'agent_status':
                this.#activity.status(body.state, body.detail, event.ts, body.chat_id ?? null, body.waits_for ?? null);
                this.#usage.observeStatus(body.state, body.detail, body.chat_id ?? null);
                return undefined;
            case 'artifact':
            case 'artifact_listed':
            case 'browser_session':
            case 'browser_frame':
            case 'browser_action':
            case 'browser_control':
            case 'browser_code':
                // Build notices have no view yet: the surfaces took the rest.
                return undefined;
            case 'chats_changed':
                void this.#sides.refresh();
                return undefined;
        }
    }
    /** A file known as given that the broker told of as waiting again, as after a backup was put back, is said to wait in the chat once the list has it. */
    #inboxChanged(): void {
        for (const [id, say] of this.#retold)
            if (this.#inbox.held(id)?.state === 'waits') {
                this.#retold.delete(id);
                say();
            }
        this.#publish();
    }
    /** Deletes a side chat. What it cancelled with it is off the list of schedules at once. */
    async #removeChat(chatId: string, cancel: readonly string[]): Promise<CommandResult> {
        const result = await this.#sides.delete(chatId, cancel);
        if (cancel.length > 0)
            void this.#schedules.refresh();
        return result;
    }
    /** A new snapshot, then the listeners: a view never reads a stale one. */
    #publish(): void {
        this.#revision++;
        this.#snapshot = this.#build();
        for (const listener of [...this.#listeners])
            listener();
    }
    #build(): AppState {
        const covered = this.#covered.thread();
        const { work } = this.#surfaces;
        // Work that names no chat may be any chat's, and in the background none may be at work.
        const isUnheard = (chatId: string | null): boolean => chatId === null ? !this.#isOpen || work.chats().some(isUnheard) : this.#missed(chatId) !== null;
        const threads = [...this.#activity.threads(chatId => this.#chats.has(chatId), isUnheard, chatId => this.#sides.called(chatId), id => this.#schedules.summaries().find(one => one.id === id)?.task ?? undefined), ...this.#surfaces.threads(chatId => !this.#isOpen || isUnheard(chatId)), ...(covered === undefined ? [] : [covered])];
        return {
            skills: [...this.#skills.skills()],
            websitePermissions: this.#sites.grants().map(grant => ({ host: grant.target, policy: 'allow' as const, grant: { key: grant.key, scope: grant.scope === 'day' ? 'day' as const : 'always' as const, madeAt: grant.made_at, endsAt: grant.ends_at ?? null, covering: grant.state === 'covering' } })),
            signedInSites: this.#profiles.profiles().map(site => ({ ...site, signIns: this.signIns.of(site.id) })),
            networkPermissions: [],
            version: 1,
            mode: 'live',
            revision: this.#revision,
            turn: this.#surfaces.work.any(chatId => this.#chats.mayHave(chatId)),
            clock: this.#clock,
            chats: this.#chats.chats(),
            messages: [...this.#chats.messages(id => this.#memory.isBehind(id)), ...this.#surfaces.messages().filter(message => this.#chats.has(message.chatId))],
            threads,
            artifacts: this.#surfaces.artifacts(),
            publications: [],
            systemEntries: [],
            goals: [...this.#goals.goals()],
            ideas: [...this.#ideas.ideas()],
            posts: [...this.#feed.posts()],
            connectors: [],
            channels: [],
            providers: [],
            purchases: [],
            browserTasks: this.#surfaces.browserTasks(),
            devices: [],
            permissions: [],
            approvalHistory: [],
            memory: [...this.#memory.entries()],
            jobs: [...this.#schedules.jobs()],
            notifications: [],
            settings: { ...this.#settings, allowlist: [] },
            spendingLimit: 0,
            spentToday: 0,
            secureItems: [],
        };
    }
}
