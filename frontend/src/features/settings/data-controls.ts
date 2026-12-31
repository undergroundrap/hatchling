// Data controls on a real install, in the demo's layout (#526): what's private,
// what Hatchling keeps, taking a copy, bringing memories in and back, and
// starting over. A number is shown only when the broker gave it, and what the
// app has no operation for is the owner's to run in a terminal, or isn't here.
// Numbers are changed in place while the page is open: nothing under a press
// is ever drawn again.
import type { AppContext } from '../../app/context.js';
import type { DataCommand } from '../../session/data-commands.js';
import type { IconName } from '../../protocol/models.js';
import type { SettingsNavigation } from './settings-navigation.js';
import { whenBackInView } from '../../app/back-in-view.js';
import { h } from '../../components/dom.js';
import { icon } from '../../components/icons.js';
import { button, markdown } from '../../components/ui.js';
import { unlessPressed } from '../../components/press.js';
import { KEEP_COMMANDS, RESET_COMMANDS } from '../../session/data-commands.js';
import { unreadableSaid } from '../../session/memory.js';
import { onThisMachine, throughOpenRouter, whereShort } from '../../session/model.js';
import { roomDiskLines } from '../../session/room-disk.js';
import { ago } from '../../session/setup.js';
import { tokensShort } from '../chat/context.js';
import { offersSideChats } from '../chat/side-chats.js';
import { inboxSummary } from '../library/live-inbox.js';
import { librarySummary } from '../library/live-library.js';
import { FORGOTTEN_ID } from '../memory/memory.js';
import { keepingSaid, SAID_ID } from '../memory/said.js';
import { importMemory } from './import-memory.js';
import { commandGroup, onWindowsSetup } from './live-data.js';
import { onThisInstall } from './security.js';
/** The pages within Data controls, by the detail that names each. */
export const DATA_TITLES = { 'data-backup': 'Download your agent data', 'data-reset': 'Reset Hatchling', 'data-space': 'Free up disk space' } as const;
/** How often what's set up is read again, in seconds: a backup, a tier and a disk's use come with no event. */
const READ_EVERY = 15;
/** How often memory is measured again while the page is looked at, in seconds. */
const MEASURE_EVERY = 60;
const GROW = 'https://github.com/undergroundrap/hatchling/blob/main/docs/storage.md#give-the-agents-room-disk-more-room';
/** Where the model in use answers: null until it's been read, or with none set up. */
function modelAt(ctx: AppContext): string | null {
    const model = ctx.model?.current();
    return model?.kind === 'read' ? model.model.endpoint : null;
}
/** What's private, in two sentences, said of the model in use. */
export function privacySaid(endpoint: string | null): string {
    const nobody = 'There’s no Hatchling account or server, and no telemetry.';
    if (endpoint === null)
        return `Hatchling keeps your data on this machine. What you say goes to the model you choose. ${nobody}`;
    if (onThisMachine(endpoint))
        return `Hatchling keeps your data on this machine, and your model runs here too. ${nobody}`;
    // Its words are the setup's (session/data-commands.ts).
    return throughOpenRouter(endpoint)
        ? `Hatchling keeps your data on this machine. What you say, and what the agent reads, goes to OpenRouter and the model’s host. ${nobody}`
        : `Hatchling keeps your data on this machine. What you say, and what the agent reads, goes to your model, ${whereShort(endpoint)}. ${nobody}`;
}
/** The privacy note in full: `endpoint` is the model in use, and `vault` how this install's vault opens, when each is known. */
export function privacyNote(endpoint: string | null, vault: string | null): string {
    const model = endpoint === null ? '' : `Your model is ${whereShort(endpoint)}. `;
    const through = 'OpenRouter and the model’s host, the company that runs the model there';
    return `## What stays here

Hatchling keeps your data on this machine. It has no account and no server of its own, and it sends nothing on its own: no telemetry, crash reports, update checks or analytics.

## What goes to your model

${model}It gets what you say, the conversation so far, what the agent reads and what its tools answer, and what’s recalled from memory. When the agent searches its memory, that can include what you wrote in earlier conversations. When Hatchling tidies its memory after you’ve stopped chatting, your model gets your memories too. ${throughOpenRouter(endpoint) ? `All of it goes to ${through}.` : `A model on this machine keeps all of it here. With a hosted model, it goes to that company${endpoint === null ? `; through OpenRouter, to ${through}` : ''}.`}

## What else can leave

Only what was turned on when Hatchling was set up, or you allowed. A search goes to the search provider. Pages and the agent’s browser reach the sites you allow. What a coding tool is given goes to its vendor. What the agent sends to a service it was granted goes to that service.

## What’s sealed

Your API keys and sign-ins, the conversation, what you wrote in earlier ones, the Library, your memories, goals and schedules are encrypted on disk.${vault === null ? '' : ` ${vault}`}

## What isn’t

The agent’s session records and context log, feed posts, ideas, decisions, a run’s temporary files, the usage and activity logs, your secrets’ names and the log of their use aren’t encrypted. Anyone who can read this disk can read them.`;
}
function privacyCard(ctx: AppContext): {
    readonly root: HTMLElement;
    readonly show: () => void;
} {
    const said = h('p', {});
    const more = button('Learn more', () => {
        const security = button('Open Your security', () => { ctx.dialogs.closeAll(); ctx.openSettings('security'); });
        ctx.dialogs.open('Your privacy', h('div', { class: 'stack' }, markdown(privacyNote(modelAt(ctx), onThisInstall(ctx.setup?.current()))), h('div', { class: 'dialog-actions' }, security)));
    }, { variant: 'link' });
    return {
        root: h('div', { class: 'settings-group privacy-card' }, icon('shield', 21), h('div', {}, h('strong', {}, 'Your privacy'), said, more)),
        show: () => say(said, privacySaid(modelAt(ctx))),
    };
}
/** Puts `words` in `node`, only when it doesn't say them already: what's selected or being read stays. */
function say(node: HTMLElement, words: string): void {
    if (node.textContent !== words)
        node.textContent = words;
}
/** One thing Hatchling keeps, as its row shows it. */
interface Kept {
    readonly icon: IconName;
    readonly name: string;
    /** How much of it there is now, a line each: null while there's none of it on this install. */
    readonly use: () => readonly string[] | null;
    /** How long it's kept, and how it goes. */
    readonly keep: string;
    readonly className?: string;
    /** The way to where it's managed. */
    readonly link: HTMLElement;
    /** Whether that way leads anywhere now: always, unless said. */
    readonly leads?: () => boolean;
}
/** A row's button to the page that manages it. */
function leads(ctx: AppContext, label: string, id: string, go: () => void): HTMLElement {
    return button(label, () => { ctx.dialogs.closeAll(); go(); }, { variant: 'link', id });
}
/** How much of the conversation its model read: only its last answer says. */
function conversationUse(ctx: AppContext): readonly string[] {
    const parts = ctx.usage?.context('main')?.parts ?? null;
    return parts === null ? [] : [`The last answer read about ${tokensShort(parts.conversation)} tokens of conversation.`];
}
function memoryUse(ctx: AppContext): readonly string[] | null {
    const usage = ctx.memoryDetails?.usage();
    if (usage === undefined || usage.kind === 'off')
        return null;
    switch (usage.kind) {
        case 'unread':
            return ['Measuring your memory…'];
        case 'failed':
            return ['Hatchling couldn’t measure your memory just now.'];
        case 'read':
            return memoryRead(usage.items, usage.size, unreadableSaid(usage.unreadable));
    }
}
/** What's kept and its size, then that some can't be read: "No memories." only when there are none of either. */
function memoryRead(items: number, size: string, unreadable: string | null): readonly string[] {
    const count = items === 0 ? 'No memories.' : `${items === 1 ? '1 memory' : `${items} memories`}, ${size}.`;
    return unreadable === null ? [count] : [...(items === 0 ? [] : [count]), unreadable];
}
function saidUse(ctx: AppContext): readonly string[] | null {
    const port = ctx.whatYouSaid;
    const listed = port?.listed() ?? 'off';
    if (!port || listed === 'off')
        return null;
    const keeping = port.keeping();
    if (listed === 'failed')
        return [port.detail()];
    if (keeping === null)
        return ['Counting your messages…'];
    if (!keeping.isOn)
        return ['Off: what you write isn’t kept for later.'];
    const said = keepingSaid(keeping, false);
    return [said === '' ? 'No messages.' : said];
}
function computerUse(ctx: AppContext): readonly string[] | null {
    const setup = ctx.setup?.current();
    if (setup?.kind !== 'read' || setup.setup.roomDisk === null)
        return null;
    return roomDiskLines(setup.setup.roomDisk, setup.setup.tier, setup.setup.windowsSetup);
}
/**
 * Whether the agent's computer can be given more room by the page that says
 * how: it's on, and the page's commands are this install's. They're for a
 * Linux terminal, and no page says them for the Windows setup's install.
 */
function computerGrows(ctx: AppContext): boolean {
    const setup = ctx.setup?.current();
    const disk = setup?.kind === 'read' ? setup.setup.roomDisk : null;
    return disk?.state === 'open' && disk.off === null && !onWindowsSetup(ctx);
}
/** What Hatchling keeps, each with its use, how long it's kept, and where it's managed. */
function stores(ctx: AppContext): readonly Kept[] {
    const { agentFiles, inbox } = ctx;
    return [
        {
            icon: 'chat', name: 'Your conversation', use: () => conversationUse(ctx),
            keep: `Kept until you start a new conversation, which clears it. What you wrote in it stays, below, unless you choose to delete that too. ${offersSideChats(ctx).isShown && ctx.sideChats !== undefined ? 'Each side chat keeps its own, until you start a new conversation there or delete the chat. ' : ''}A model is given the latest exchanges, and what you said before them.`,
            link: leads(ctx, 'Open the chat', 'kept-open-chat', () => ctx.navigate('chat', 'main')),
        },
        {
            icon: 'search', name: 'What you’ve said', use: () => saidUse(ctx),
            keep: 'Your own messages, so the agent can find them in later conversations. Kept until you delete them, there’s no more room for the oldest, or you reset the conversation or the agent.',
            link: leads(ctx, 'Open what you’ve said', 'kept-open-said', () => { ctx.navigate('memory'); document.getElementById(SAID_ID)?.focus(); }),
        },
        {
            icon: 'library', name: 'The Library', use: () => agentFiles === undefined ? null : [librarySummary(agentFiles)],
            keep: 'Files and folders the agent gave you. Kept until you remove them or reset the agent.',
            link: leads(ctx, 'Open the Library', 'given-open-library', () => ctx.navigate('library')),
        },
        {
            icon: 'paperclip', name: 'Given to the agent', use: () => inbox === undefined ? null : [inboxSummary(inbox)],
            keep: 'Files you gave the agent, which it can read and can’t change. Kept until you remove them or reset the agent.',
            link: leads(ctx, 'Open the inbox', 'kept-open-inbox', () => ctx.navigate('library', 'inbox')),
        },
        {
            icon: 'memory', name: 'Memory', use: () => memoryUse(ctx),
            keep: 'Kept until it’s forgotten or you reset the agent. What the agent forgets can be restored for up to 30 days. What you forget can’t be.',
            link: leads(ctx, 'Open Memory', 'kept-open-memory', () => ctx.navigate('memory')),
        },
        {
            icon: 'laptop', name: 'Your agent’s computer', className: 'room-disk', use: () => computerUse(ctx),
            keep: 'The disk your agent works on. Kept until you reset the agent, which wipes it.',
            link: h('a', { class: 'button link', id: 'kept-grow', href: GROW, target: '_blank', rel: 'noopener noreferrer' }, 'Give it more room'),
            leads: () => computerGrows(ctx),
        },
    ];
}
function storeRow(kept: Kept): {
    readonly root: HTMLElement;
    readonly show: () => void;
} {
    const use = h('div', { class: 'kept-use' });
    const root = h('div', { class: ['reference-setting-row kept-store', kept.className].filter(Boolean).join(' ') }, h('span', { class: 'website-icon' }, icon(kept.icon, 18)), h('div', { class: 'setting-row-copy' }, h('h4', {}, kept.name), use, h('p', { class: 'setting-description' }, kept.keep)), kept.link);
    let lines: HTMLElement[] = [];
    const show = (): void => {
        const said = kept.use();
        root.hidden = said === null;
        if (said === null)
            return;
        kept.link.hidden = kept.leads?.() === false;
        if (said.length !== lines.length) {
            lines = said.map(() => h('p', { class: 'setting-description' }));
            use.replaceChildren(...lines);
        }
        lines.forEach((line, place) => say(line, said[place] ?? ''));
    };
    return { root, show };
}
/**
 * Shows now, then each second while `root` is on screen. What's set up is
 * read again now and at times, since nothing tells of a change. A page that
 * shows what's `kept` reads memory, the inbox and what they've said too, now and as the owner
 * comes back to this window; and memory each minute, since the agent keeps
 * some without the app being told, but no oftener: it reads all of it.
 */
function keepUp(ctx: AppContext, root: HTMLElement, show: () => void, kept = false): void {
    // It can take a button away, or put another in its place: not while that's held down (#1462).
    const again = (): void => {
        if (root.isConnected)
            show();
    };
    /** Reads what `asked` asks for, unless its last answer is still to come or nobody is looking. */
    const reader = (asked: () => Promise<void> | undefined): (() => void) => {
        let reading = false;
        return () => {
            if (reading || document.hidden)
                return;
            reading = true;
            void Promise.allSettled([asked()]).then(() => {
                reading = false;
                unlessPressed(again);
            });
        };
    };
    const readSetup = reader(() => ctx.setup?.refresh());
    const readMemory = reader(() => ctx.memoryDetails?.measure());
    const readInbox = reader(() => ctx.inbox?.opened());
    const readSaid = reader(() => ctx.whatYouSaid?.measure());
    show();
    readSetup();
    let stopSeeing = (): void => undefined;
    if (kept) {
        readMemory();
        readInbox();
        readSaid();
        stopSeeing = whenBackInView(() => {
            if (!root.isConnected)
                return;
            readMemory();
            readInbox();
            readSaid();
        });
    }
    let seconds = 0;
    const timer = setInterval(() => {
        if (!root.isConnected) {
            clearInterval(timer);
            stopSeeing();
            return;
        }
        unlessPressed(again);
        seconds++;
        if (seconds % READ_EVERY === 0)
            readSetup();
        if (kept && seconds % MEASURE_EVERY === 0)
            readMemory();
    }, 1000);
}
/** Data controls, or the page within it that `nested` is at. */
export function liveDataControls(ctx: AppContext, nested: SettingsNavigation): HTMLElement {
    const stack = (...parts: HTMLElement[]): HTMLElement => h('div', { class: 'settings-stack data-controls-stack' }, ...parts);
    /** A page within Data controls, which keeps up as this one does. */
    const kept = ({ parts, show }: NestedPage): HTMLElement => {
        const page = stack(...parts);
        keepUp(ctx, page, show);
        return page;
    };
    switch (nested.detail) {
        case 'data-backup':
            return kept(backupPage(ctx));
        case 'data-reset':
            return kept(resetPage(ctx));
        case 'data-space':
            return stack(...spacePage());
        default:
    }
    const row = (title: string, id: string, action: () => void): HTMLElement => {
        const control = button(title, action, { variant: 'ghost', className: 'data-navigation-row', id });
        control.append(icon('chevron', 16));
        return control;
    };
    const privacy = privacyCard(ctx);
    const rows = stores(ctx).map(storeRow);
    const bring = row('Import memory', 'data-import', () => importMemory(ctx));
    const recover = row('Recover deleted memories', 'data-recover', () => {
        ctx.dialogs.closeAll();
        ctx.navigate('memory');
        document.getElementById(FORGOTTEN_ID)?.focus();
    });
    const space = row('Free up disk space', 'data-space', () => nested.open('data-space'));
    const root = stack(privacy.root, h('section', {}, h('h3', { class: 'settings-section-title' }, 'What Hatchling keeps'), h('div', { class: 'settings-group reference-list' }, ...rows.map(each => each.root))), h('div', { class: 'settings-group data-links-card' }, bring, row('Download your agent data', 'data-backup', () => nested.open('data-backup')), space, recover), h('section', {}, h('div', { class: 'settings-group data-reset-card' }, button('Reset Hatchling', () => nested.open('data-reset'), { variant: 'danger', id: 'data-reset' })), h('p', { class: 'data-description' }, 'Clear the conversation, the agent or everything. Nothing is cleared until you run a command and confirm it.')));
    keepUp(ctx, root, () => {
        privacy.show();
        rows.forEach(each => each.show());
        const listed = ctx.memoryDetails?.listed() ?? 'off';
        bring.hidden = listed === 'off';
        const forgotten = ctx.memoryDetails?.forgotten();
        recover.hidden = forgotten?.kind !== 'read' || forgotten.entries.length === 0;
        space.hidden = !onWindowsSetup(ctx);
    }, true);
    return root;
}
/** How the commands are run, and why they aren't buttons. */
function terminalNote(ctx: AppContext): string {
    return `${onWindowsSetup(ctx) ? 'To run one, open PowerShell from the Start menu yourself, paste it there and press Enter. They work from outside Hatchling' : 'These run in a terminal on this machine, with sudo'}, so no agent can reach them.`;
}
/** A page within Data controls: its parts, and what puts what's known now in them. */
interface NestedPage {
    readonly parts: readonly HTMLElement[];
    readonly show: () => void;
}
/** The group of commands `title`, as they're typed on this install: made again only when that's found to be another way. */
function commandsHere(ctx: AppContext, title: string, items: readonly DataCommand[]): NestedPage {
    const root = h('div', {});
    let windows: boolean | null = null;
    return {
        parts: [root],
        show: () => {
            const now = onWindowsSetup(ctx);
            if (now === windows)
                return;
            windows = now;
            root.replaceChildren(commandGroup(ctx, title, items));
        },
    };
}
/** The sealed backup: what it holds, when the last was made, and how to make one or put it back. */
function backupPage(ctx: AppContext): NestedPage {
    const holds = h('p', { class: 'data-description' });
    const note = h('p', { class: 'settings-note' });
    const commands = commandsHere(ctx, 'Keep a copy', KEEP_COMMANDS);
    return {
        parts: [holds, note, ...commands.parts],
        show: () => {
            const setup = ctx.setup?.current();
            const last = setup?.kind !== 'read' ? '' : setup.setup.lastBackup === null ? ' No backup has been made yet.' : ` Your last backup was made ${ago(setup.setup.lastBackup, Math.floor(Date.now() / 1000))}.`;
            say(holds, `A backup is one sealed file with your vault and what the agent has. It’s saved in /var/lib/hatchling-backups, where the newest five are kept. It doesn’t hold the files in your agent’s computer, those you gave it too.${last}`);
            say(note, `${onWindowsSetup(ctx) ? 'Hatchling Tools → Make a backup, in the Start menu, makes one too. ' : ''}${terminalNote(ctx)}`);
            commands.show();
        },
    };
}
/** The three resets: what each clears, and that it can't be undone. */
function resetPage(ctx: AppContext): NestedPage {
    const note = h('p', { class: 'settings-note' });
    const commands = commandsHere(ctx, 'Start over', RESET_COMMANDS);
    return {
        parts: [
            h('div', { class: 'notice' }, icon('warning', 20), h('p', {}, 'A reset can’t be undone. Each one asks you to confirm and makes a backup first. That backup is the only way back, and it doesn’t hold the files in your agent’s computer.')),
            note, ...commands.parts,
        ],
        show: () => {
            say(note, `${terminalNote(ctx)} Resetting the agent doesn’t change who can open your vault.`);
            commands.show();
        },
    };
}
/** Giving Windows back what's free: the Start menu's own tool, on an install the Windows setup made. */
function spacePage(): HTMLElement[] {
    return [
        h('p', { class: 'data-description' }, 'Windows keeps Hatchling in one file, which grows and never shrinks by itself. Deleting files inside Hatchling doesn’t give Windows the space back.'),
        h('p', { class: 'data-description' }, 'Hatchling Tools → Free up disk space, in the Start menu, does. It says what it will do and waits for you to type yes, then Windows asks for an administrator. It never removes your data. It stops Hatchling and everything else that runs in WSL while it works.'),
        h('p', { class: 'data-description' }, 'Your agent’s computer keeps the size it has.'),
    ];
}
