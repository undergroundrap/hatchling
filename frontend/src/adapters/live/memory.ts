// What the agent is given from the owner's memory, as the broker keeps it:
// what the agent asked to keep and the owner approved. Listed when the
// connection opens and when an approval is decided, and forgotten from the
// Memory page. The list is the broker's, never this app's guess.
import type { CommandResult, MemoryEntry } from '../../protocol/models.js';
import type { ChatMemoryView, ForgottenEntry, MemoryDetail, MemoryDetailsPort, MemoryDocumentView, MemoryForgottenView, MemoryListView, MemoryLoopView, MemoryModeView, MemoryReading, MemorySave, MemoryUsageView } from '../../session/memory.js';
import { MEMORY_KINDS, NONE_READABLE } from '../../session/memory.js';
import { refusalOf } from '../../session/refusal.js';
import type { ReadRefusal } from '../../session/refusal.js';
import { siteShown } from '../../session/site.js';
import type { LiveClient, Reply } from './client.js';
import { fileOf } from './memory-file.js';
import type { ForgottenMemory, Kept, KeptFrom, KeptOp, KeptResult, LoopLeft, LoopReport, MemoryUsage, SaidKept, UiEvent } from './protocol/generated.js';
/** The most pages a list is read for, each of them about 48 KB or its last: more than anyone's memory is, so one that goes on is a fault. */
const MOST_PAGES = 1000;
const FORGOTTEN = 'Forgotten. The agent isn’t given it any more.';
/** What the broker says became of the owner's messages as a memory was forgotten (WO-081). */
interface Went {
    readonly messages?: number;
    readonly alike?: number;
    readonly stayed?: readonly SaidKept[];
    readonly unread?: boolean;
}
/** That, in the page's words: those that say it went, for good, and those that mention it, or only a part of it, stayed. Empty when there are none. */
export function wentSaid({ messages = 0, alike = 0, unread = false }: Went): string {
    return [
        messages === 0 ? '' : `${messages === 1 ? 'One message' : `${messages} messages`} of yours went too, for good.`,
        alike === 0 ? '' : `${alike === 1 ? 'One other mentions it or a part of it and is' : `${alike} others mention it or a part of it and are`} still kept: look under What you’ve said, on your Memory page.`,
        unread ? 'Some of your messages couldn’t be read, so one that says it may still be there.' : '',
    ].filter(words => words !== '').join(' ');
}
const CONFIRMED = 'Confirmed: it’s still so, as of today.';
/** What setting the mode is answered, by what it is now. */
const MODE_SET: Readonly<Record<'automatic' | 'ask', string>> = {
    automatic: 'Memory is automatic: what you tell the agent about yourself is kept at once, unless the conversation read something from outside or it repeats what a skill says. What you ask it to remember in so many words is kept in your own.',
    ask: 'The agent asks you first now: nothing is kept until you approve its words.',
};
/** What switching the memory loop is answered, by what it is now. */
const LOOP_SET = {
    on: 'The memory loop is on: an hour after you last chat, it tidies your memory.',
    off: 'The memory loop is off: nothing is tidied in the background.',
} as const;
/** What asking to tidy now is answered (#846), by whether the loop is on. */
const LOOP_NOW = {
    on: 'The memory loop runs within a minute, once no chat is answering. Its report here says what it did.',
    off: 'The memory loop is off: turn it on to tidy now.',
} as const;
/** After "Tidy now", how often the report is asked for again, in milliseconds, and how many times: ten minutes. The broker tells of no run that kept nothing. */
const LOOK_EVERY = 20000, MOST_LOOKS = 30;
/** What's told, to who hears the page, when "Tidy now" is no longer waited for and no run has ended (#1539). */
const NOT_TIDIED_YET = 'There’s no news of your memory being tidied yet. Open the Memory page again later to see.';
/** Whether `report` is of a later try of the memory loop than `last` is: one that applied, or one that came to nothing (#1539). While a run goes, the broker may say an older one came to nothing: that isn't what's waited for. */
function isOfALaterTry(report: LoopReport, last: LoopReport): boolean {
    const failed = report.failed ?? null;
    return report.last_run !== last.last_run || (failed !== null && failed.at > (last.failed?.at ?? 0));
}
/** How long ago `then` was, at `now`, both Unix seconds: "2 hours ago". */
export function since(then: number, now: number): string {
    const secs = Math.max(0, now - then);
    const count = (n: number, one: string): string => `${n} ${one}${n === 1 ? '' : 's'} ago`;
    if (secs < 60)
        return 'just now';
    if (secs < 3600)
        return count(Math.floor(secs / 60), 'minute');
    if (secs < 86400)
        return count(Math.floor(secs / 3600), 'hour');
    return count(Math.floor(secs / 86400), 'day');
}
/** What the memory loop found and didn't keep, by why (#1458), in the page's words: empty when nothing. */
function leftOut(report: LoopReport): string {
    const by = report.dropped ?? {};
    const parts = ([
        [by.not_theirs ?? 0, 'not from your own messages'],
        [by.unsaid ?? 0, 'your words don’t quite say'],
        [by.known ?? 0, 'remembered already'],
        [by.refused ?? 0, 'you’d said no to'],
        [by.secret ?? 0, 'with a secret in it'],
        [by.unfit ?? 0, 'not worded so it can be kept'],
        [by.tidying ?? 0, 'a tidying it may not do'],
    ] as const).filter(([n]) => n > 0);
    const all = parts.reduce((sum, [n]) => sum + n, 0);
    return all === 0 ? '' : ` It left out ${all}: ${parts.map(([n, why]) => `${n} ${why}`).join(', ')}.`;
}
/** Why the memory loop left something out (WO-081), in the page's words. */
const LEFT: Readonly<Record<LoopLeft['why'], string>> = {
    only_that_day: 'It mattered that day, not later.',
    guess: 'Keeping it would have been a guess.',
    not_theirs: 'The words may not be your own.',
    unsaid: 'What it would have kept isn’t quite what you said.',
    refused: 'You’d said no to it.',
    secret: 'It held a secret.',
    unfit: 'It isn’t worded so it can be kept.',
    unanswered: 'It passed over this message twice.',
};
/** The messages the memory loop passed over, or that may be pasted (WO-081), in the page's words: empty when none. */
function passedOver(report: LoopReport): string {
    const again = report.answers?.again ?? 0, unanswered = report.answers?.unanswered ?? 0, pasted = report.answers?.pasted ?? 0;
    const count = (n: number): string => n === 1 ? '1 message' : `${n} messages`;
    return `${again === 0 ? '' : ` It passed over ${count(again)}, and reads ${again === 1 ? 'it' : 'them'} once more the next night.`}${unanswered === 0 ? '' : ` It passed over ${count(unanswered)} twice, and doesn’t read ${unanswered === 1 ? 'it' : 'them'} again.`}${pasted === 0 ? '' : ` ${pasted === 1 ? '1 message was' : `${pasted} messages were`} long, or in three or more parts, so ${pasted === 1 ? 'it' : 'they'} may be pasted text, and ${pasted === 1 ? 'wasn’t' : 'weren’t'} read as your own words.`}`;
}
/** Why the memory loop's last try came to nothing (#1539), in the page's words, by the broker's word for it. One that isn't here, of a later version say, is said without a reason. */
const NOTHING_CAME: ReadonlyMap<string, string> = new Map([
    ['stopped', 'it broke off before it was done'],
    ['unfinished', 'it ended without handing anything back'],
    ['refused', 'what came of it didn’t pass Hatchling’s checks, so none of it was used'],
    ['unreadable', 'Hatchling couldn’t read what it needed for it'],
    ['not_started', 'it couldn’t be started'],
    ['not_kept', 'what it found couldn’t be kept'],
    ['unchecked', 'Hatchling couldn’t check what it found for the secrets you’ve saved in it'],
    ['too_small', 'the model in use then couldn’t take in enough at once for it'],
    ['key_refused', 'the model’s provider refused Hatchling’s key'],
    ['calls_used_up', 'the model’s calls were used up'],
    ['interrupted', 'Hatchling was stopped in the middle of it'],
]);
/** When the memory loop is tried again, in the page's words, by the broker's word for it. */
const TRIED_AGAIN: ReadonlyMap<string, string> = new Map([
    ['after_next_chat', 'It’s tried again an hour after you next chat.'],
    ['after_last_chat', 'It’s tried again an hour after your last chat.'],
    ['soon', 'It’s tried again as soon as it can be.'],
]);
/** That the memory loop's last try came to nothing, when, why and when it's tried again (#1539), as far as each is known: null when it didn't. */
export function nothingCameSaid(report: LoopReport, now: number): string | null {
    const failed = report.failed ?? null;
    if (failed === null)
        return null;
    const why = NOTHING_CAME.get(failed.why), again = TRIED_AGAIN.get(failed.again ?? '');
    // What the runs before it left of a night was still to be read.
    const which = report.more === true ? 'The try at the rest' : 'The last try';
    return `${which} came to nothing, ${since(failed.at, now)}${why === undefined ? '' : `: ${why}`}.${again === undefined ? '' : ` ${again}`}`;
}
/**
 * What the memory loop last did, in the page's words (WO-058): "Tidied 2
 * hours ago: merged 2, corrected 1." Only its counts, never what it read.
 */
export function loopSaid(report: LoopReport, now: number): string {
    const lead = report.on ? '' : 'The memory loop is off. ';
    const last = report.last_run ?? null;
    // It has run, and never yet done anything (#1539).
    if (last === null && (report.failed ?? null) !== null)
        return `${lead}Your memory hasn’t been tidied yet.`;
    if (last === null)
        return report.on ? 'The memory loop hasn’t run yet: it tidies your memory an hour after you last chat.' : `${lead}It hasn’t run yet.`;
    const parts = [
        [report.merged, `merged ${report.merged}`],
        [report.corrected, `corrected ${report.corrected}`],
        [report.kept, `kept ${report.kept}`],
        [report.asked, `asked you about ${report.asked}`],
        [report.waiting, `${report.waiting} waiting for you`],
    ] as const;
    const did = parts.filter(([n]) => n > 0).map(([, words]) => words);
    // Applied nothing: what it proposed and Hatchling refused isn't "nothing
    // needed changing" (#857).
    return `${lead}Tidied ${since(last, now)}: ${did.length === 0 ? 'nothing changed' : did.join(', ')}.${leftOut(report)}${passedOver(report)}${report.more ? ' It hasn’t read everything yet.' : ''}`;
}
/** A model server's `host:port` as the page names it: its host, and its port when that says more. */
export function serverNamed(server: string): string {
    return siteShown(server);
}
/** The messages the memory loop passes over (#806), in the page's words: null when none. */
export function elsewhereSaid(report: LoopReport): string | null {
    const count = report.elsewhere ?? 0;
    if (count === 0)
        return null;
    const here = report.server ? serverNamed(report.server) : 'the model in use';
    return count === 1
        ? `It hasn’t read 1 message. As far as Hatchling knows, you didn’t send it to ${here}, so the memory loop doesn’t either. It’s read once you switch back to where you sent it, or to a model on this computer.`
        : `It hasn’t read ${count} messages. As far as Hatchling knows, you didn’t send them to ${here}, so the memory loop doesn’t either. They’re read once you switch back to where you sent them, or to a model on this computer.`;
}
const SAID: Readonly<Record<Exclude<KeptResult['result'], 'listed' | 'forgotten' | 'confirmed' | 'mode' | 'loop' | 'document' | 'would_save' | 'saved' | 'changed_since' | 'not_saved' | 'usage' | 'recently_forgotten' | 'restored'>, string>> = {
    not_found: 'That was no longer kept.',
    off: 'Hatchling keeps no memory on this install: its configuration doesn’t give it a place (HATCHLING_MEMORY_DIR).',
    failed: 'Hatchling couldn’t change your memory. Its log says why.',
};
const REFUSED = 'This connection may not change your memory.';
const UNEXPECTED = 'Hatchling answered with something else, so nothing is confirmed. Check your memory again.';
/** The characters drawn as nothing, or that change what's around them unseen: the ones the broker's `hidden` names (`recall_index.rs`). */
const HIDDEN = /[\u{AD}\u{34F}\u{61C}\u{115F}\u{1160}\u{17B4}\u{17B5}\u{180B}-\u{180F}\u{200B}-\u{200F}\u{202A}-\u{202E}\u{2060}-\u{206F}\u{3164}\u{FE00}-\u{FE0F}\u{FEFF}\u{FFA0}\u{FFF0}-\u{FFFB}\u{13430}-\u{1343F}\u{1BCA0}-\u{1BCA3}\u{1D173}-\u{1D17A}\u{E0000}-\u{E0FFF}]/gu;
/**
 * The words that title an entry, cut as the broker's `title_of` cuts them
 * (#1188): its first line, without hidden characters, at a word near 60
 * characters. Counted in whole characters, so an emoji is never split.
 */
export function titleOf(content: string): string {
    const end = content.search(/[\n\r\u2028\u2029]/);
    const line = (end === -1 ? content : content.slice(0, end)).replace(HIDDEN, '').replace(/\p{Cc}/gu, ' ').trim();
    const characters = Array.from(line);
    if (characters.length <= 60)
        return line;
    const cut = characters.slice(0, 60);
    const space = cut.lastIndexOf(' ');
    return `${(space > 20 ? cut.slice(0, space) : cut).join('').trimEnd()}…`;
}
/** What's kept, as the Memory page shows it. */
export function entryOf(kept: Kept): MemoryEntry {
    const day = new Date(kept.kept_at * 1000).toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' });
    return {
        id: kept.id,
        kind: 'memory',
        title: titleOf(kept.content),
        body: kept.content,
        date: kept.kept_by === 'automatic' ? `Kept automatically, ${day}` : kept.from?.from === 'edit' ? `Written by you, ${day}` : kept.approved ? `Approved by you, ${day}` : `Kept ${day}`,
        closeness: 0,
    };
}
/** A day, as the page says it. */
function dayOf(secs: number): string {
    return new Date(secs * 1000).toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' });
}
/** Where memories came from, as the map names each source (WO-062). */
function sourceOf(from: KeptFrom): string {
    switch (from.from) {
        case 'chat': return from.chat === 'local' ? 'Your chat' : 'Other chats';
        case 'run': return 'Scheduled runs';
        case 'loop': return 'The memory loop';
        case 'approval': return 'Approved by you';
        case 'edit': return 'Your MEMORY file';
        case 'not_recorded': return 'Not recorded';
    }
}
/** A size in the page's words. */
export function sizeOf(bytes: number): string {
    if (bytes < 1024)
        return bytes === 1 ? '1 byte' : `${bytes} bytes`;
    if (bytes < 1024 * 1024)
        return `${Math.round(bytes / 1024)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
/** When something last happened, in the page's words, as of `now` (Unix seconds). */
export function agoOf(secs: number | null | undefined, now: number): string {
    if (secs === null || secs === undefined)
        return 'never';
    const days = Math.floor(Math.max(0, now - secs) / 86400);
    if (days === 0)
        return 'today';
    if (days === 1)
        return 'yesterday';
    return days < 60 ? `${days} days ago` : dayOf(secs);
}
/** A share of the whole, in plain words: "all", "about half", "about a third"... */
export function shareOf(part: number, whole: number): string {
    if (whole <= 0 || part >= whole)
        return 'all';
    const share = part / whole;
    const named: readonly (readonly [
        number,
        string
    ])[] = [[3 / 4, 'about three quarters'], [2 / 3, 'about two thirds'], [1 / 2, 'about half'], [1 / 3, 'about a third'], [1 / 4, 'about a quarter'], [1 / 5, 'about a fifth']];
    const near = named.find(([value]) => Math.abs(share - value) <= 0.04);
    if (near)
        return near[1];
    return share < 0.01 ? 'less than one in a hundred' : `about ${Math.round(share * 100)} in a hundred`;
}
/** How much the agent can be shown, and what's unused, in one or two sentences. */
export function healthOf(usage: MemoryUsage): string {
    const unreadable = usage.unread ?? 0;
    if (usage.items === 0)
        return unreadable > 0 ? NONE_READABLE : 'Nothing is kept yet.';
    const share = shareOf(usage.shown, usage.items);
    const shown = unreadable > 0 ? `Of your memory that can be read, Hatchling can show the agent ${share} at once.` : `Hatchling can show the agent ${share} of your memory at once.`;
    const unused = [
        usage.never_recalled > 0 ? `${usage.never_recalled} ${usage.never_recalled === 1 ? 'memory has' : 'memories have'} never been used` : '',
        usage.idle > 0 ? `${usage.idle} ${usage.idle === 1 ? 'hasn’t' : 'haven’t'} been used in 90 days` : '',
    ].filter(Boolean);
    return unused.length ? `${shown} ${unused.join(', and ')}.` : shown;
}
/** The memory map as the page shows it, as of `now` (Unix seconds). */
export function usageOf(usage: MemoryUsage, now: number): MemoryUsageView {
    const sources = new Map<string, number>();
    for (const source of usage.sources) {
        const label = sourceOf(source.from);
        sources.set(label, (sources.get(label) ?? 0) + source.items);
    }
    return {
        kind: 'read',
        items: usage.items,
        size: sizeOf(usage.bytes),
        sources: [...sources].map(([label, items]) => ({ label, items, share: usage.items > 0 ? items / usage.items : 0 })).sort((a, b) => b.items - a.items),
        scopes: usage.scopes.map(scope => ({
            label: scope.scope === 'user' ? 'Yours' : scope.scope === 'project' ? 'This machine’s work' : scope.scope,
            items: scope.items,
            size: sizeOf(scope.bytes),
            lastUsed: agoOf(scope.last_recalled, now),
            lastChanged: agoOf(scope.last_changed, now),
        })),
        health: healthOf(usage),
        file: `Your MEMORY file is ${sizeOf(usage.document_bytes)} of ${sizeOf(usage.document_max_bytes)}, with ${usage.document_items} of ${usage.document_max_items} memories.`,
        unreadable: usage.unread ?? 0,
    };
}
/** Where a memory came from, as the page says it. */
function originOf(kept: Kept): string {
    const from = kept.from ?? { from: 'not_recorded' };
    switch (from.from) {
        case 'chat': return from.chat === 'local' ? 'Asked to remember in your chat' : 'Asked to remember in a chat';
        case 'run': return 'Asked to remember by a scheduled run';
        case 'approval': return 'Approved by you';
        case 'not_recorded': return 'Where it came from isn’t recorded';
        case 'edit': return 'Written by you in your MEMORY file';
        // In the owner's own words (WO-081), it says when they said them.
        case 'loop': return typeof kept.said_at === 'number' ? `Kept by the memory loop: you said so on ${dayOf(kept.said_at)}` : 'Kept by the memory loop';
    }
}
/** What the Memory page says of a kept memory beyond its words. */
export function detailOf(kept: Kept): MemoryDetail {
    return {
        recorded: kept.from?.from !== 'not_recorded',
        kind: MEMORY_KINDS.find(each => each.id === kept.kind)?.label ?? null,
        why: kept.why ?? null,
        howToApply: kept.how_to_apply ?? null,
        description: kept.description ?? null,
        absence: kept.absence ?? false,
        origin: originOf(kept),
        confirmed: kept.confirmed_at === undefined || kept.confirmed_at === null || kept.confirmed_at === kept.kept_at ? null : `Last confirmed ${dayOf(kept.confirmed_at)}`,
        due: kept.due ?? false,
        replaces: kept.replaces ?? null,
        bringsBack: kept.brings_back ?? null,
        automatic: kept.kept_by === 'automatic',
        // The memory loop's (WO-058): it says so since v28 (WO-062); before,
        // kept automatically by a background run. A chat's is from its chat,
        // and no other run keeps one at once.
        byLoop: kept.from?.from === 'loop' || (kept.kept_by === 'automatic' && kept.from?.from === 'run'),
        merged: kept.merged ?? [],
        earlier: kept.earlier ?? [],
        loopAsked: kept.loop_asked ?? null,
    };
}
/** What a change is answered: anything but a listing. */
type Changed = Exclude<KeptResult, {
    result: 'listed';
}>;
/** A memory the agent forgot (WO-068), as the page shows it. */
export function forgottenOf(forgotten: ForgottenMemory): ForgottenEntry {
    return { id: forgotten.id, body: forgotten.content, date: `Forgotten ${dayOf(forgotten.forgotten_at)}. You can restore it until ${dayOf(forgotten.until)}.` };
}
const RESTORED = 'Restored. The agent is given it again from the next chat.';
const NOT_RESTORABLE = 'That can’t be restored any more: it was restored already, or 30 days have passed.';
/** What the owner has said, beside their memories (WO-081). */
export interface SaidBeside {
    /** Told how many of their messages stayed as they forgot a memory, though they mention it or a part of it, and the newest of them. */
    stayed(alike: number, messages: readonly SaidKept[]): void;
    /** Whether any is kept. */
    isAny(): boolean;
    /** Reads what the message `id` says, so that `shown` gives it. */
    show(id: string): Promise<CommandResult>;
    /** What the message `id` says, once it was read and as long as it's there. */
    shown(id: string): string | null;
}
export class LiveMemory implements MemoryDetailsPort {
    readonly #client: LiveClient;
    readonly #changed: () => void;
    readonly #nextId: () => string;
    #entries: readonly MemoryEntry[] = [];
    #details = new Map<string, MemoryDetail>();
    /** The side chats that keep something of their own (WO-082). */
    #inChats: readonly string[] = [];
    /** How many the list left out because they can't be read (#1571). */
    #unreadable = 0;
    #mode: MemoryModeView = 'unread';
    #refused: ReadRefusal | null = null;
    #listed: MemoryListView = 'unread';
    #loop: MemoryLoopView = { kind: 'unread' };
    #usage: MemoryUsageView = { kind: 'unread' };
    #forgotten: MemoryForgottenView = { kind: 'unread' };
    #document: MemoryDocumentView = { kind: 'unread' };
    #newest: string | null = null;
    /** How many times the list has been asked for. */
    #asked = 0;
    readonly #now: () => number;
    /** How many times the owner had the loop run now: the last press is the one waited for. */
    #presses = 0;
    #ready = false;
    #fresh = false;
    /** Whether a page has asked how much is kept. */
    #shown = false;
    readonly #said: SaidBeside;
    /** What waits on the Memory page is read again after a forget: some of it may have gone too. */
    readonly #forgot: () => void;
    /** The hosted model's server the loop's report named last, whose say over the owner's messages is theirs to give (#806). */
    #server: string | null = null;
    constructor(client: LiveClient, changed: () => void, nextId: () => string, now: () => number = () => Math.floor(Date.now() / 1000), said: SaidBeside = { stayed: () => undefined, isAny: () => false, show: () => Promise.resolve({ ok: false, message: '' }), shown: () => null }, forgot: () => void = () => undefined) {
        this.#forgot = forgot;
        this.#client = client;
        this.#said = said;
        this.#changed = changed;
        this.#nextId = nextId;
        this.#now = now;
        client.subscribe(() => this.#watch());
    }
    /** What's kept, the newest first. */
    entries(): readonly MemoryEntry[] {
        return this.#entries;
    }
    inChats(): readonly string[] {
        return this.#inChats;
    }
    unreadable(): number {
        return this.#unreadable;
    }
    async ofChat(chatId: string): Promise<ChatMemoryView> {
        const { outcome, all, unreadable } = await this.#pages(() => true, chatId);
        const forgotten = outcome?.result === 'listed' ? await this.#ask({ op: 'recently_forgotten', chat_id: chatId }) : outcome;
        if (forgotten?.result !== 'recently_forgotten')
            return { kind: forgotten?.result === 'off' ? 'off' : 'failed' };
        return { kind: 'read', entries: all.map(entryOf), forgotten: forgotten.forgotten.map(forgottenOf), unreadable };
    }
    of(id: string): MemoryDetail | undefined {
        return this.#details.get(id);
    }
    async confirm(id: string): Promise<CommandResult> {
        const outcome = await this.#change({ op: 'confirm', id });
        if (typeof outcome === 'string')
            return { ok: false, message: outcome };
        if (outcome.result === 'confirmed' || outcome.result === 'not_found')
            await this.#moved();
        return outcome.result === 'confirmed' ? { ok: true, message: CONFIRMED } : { ok: false, message: this.#says(outcome) };
    }
    mode(): MemoryModeView {
        return this.#mode;
    }
    listed(): MemoryListView {
        return this.#listed;
    }
    refused(): ReadRefusal | null {
        return this.#refused;
    }
    fresh(): boolean {
        return this.#fresh;
    }
    opened(): Promise<void> {
        // The memory map (WO-062) is read only for the page that shows it.
        return this.#ready ? this.retry().then(() => this.measure()) : Promise.resolve();
    }
    async measure(): Promise<void> {
        this.#shown = true;
        if (!this.#ready)
            return;
        await this.#readUsage();
        await this.#readForgotten();
    }
    async retry(): Promise<void> {
        await this.refresh();
        await this.#readMode();
        await this.#readLoop();
    }
    usage(): MemoryUsageView {
        return this.#usage;
    }
    /** The memory map (WO-062): read with the rest, settled once read or not. */
    async #readUsage(): Promise<void> {
        const outcome = await this.#ask({ op: 'usage' });
        this.#usage = outcome?.result === 'usage' ? usageOf(outcome.usage, this.#now()) : { kind: outcome?.result === 'off' ? 'off' : 'failed' };
        this.#changed();
    }
    forgotten(): MemoryForgottenView {
        return this.#forgotten;
    }
    /** What the agent forgot (WO-068): read with the map, settled once read or not. */
    async #readForgotten(): Promise<void> {
        const outcome = await this.#ask({ op: 'recently_forgotten' });
        this.#forgotten = outcome?.result === 'recently_forgotten' ? { kind: 'read', entries: outcome.forgotten.map(forgottenOf) } : { kind: outcome?.result === 'off' ? 'off' : 'failed' };
        this.#changed();
    }
    /** Whether `id` is a wish set aside for one that's kept, which can be brought back (WO-081). */
    isBehind(id: string): boolean {
        return [...this.#details.values()].some(({ bringsBack }) => bringsBack === id);
    }
    async restore(id: string): Promise<CommandResult> {
        const outcome = await this.#change({ op: 'restore', id });
        if (typeof outcome === 'string')
            return { ok: false, message: outcome };
        // Either way, what's kept and what's forgotten may have moved on.
        if (outcome.result === 'restored' || outcome.result === 'not_found') {
            await this.#moved();
            await this.#readForgotten();
        }
        if (outcome.result === 'restored')
            return { ok: true, message: RESTORED };
        return { ok: false, message: outcome.result === 'not_found' ? NOT_RESTORABLE : this.#says(outcome) };
    }
    /** Off, the server's say is offered while some wait for it, and while messages are kept that a search for it holds back (WO-081). */
    loop(): MemoryLoopView {
        const loop = this.#loop, server = this.#server;
        if (loop.kind !== 'read')
            return loop;
        const left = loop.left.map(each => ({ ...each, words: each.message === null ? null : this.#said.shown(each.message) }));
        if (loop.reads === null && server !== null && this.#said.isAny())
            return { ...loop, left, reads: { server, name: serverNamed(server), on: false } };
        return { ...loop, left };
    }
    async setLoop(on: boolean): Promise<CommandResult> {
        const outcome = await this.#change({ op: 'set_loop', on });
        if (typeof outcome === 'string')
            return { ok: false, message: outcome };
        if (outcome.result !== 'loop')
            return { ok: false, message: this.#says(outcome) };
        this.#loop = this.#loopOf(outcome.report);
        // Off, no run comes: none is waited for.
        if (!outcome.report.on)
            this.#presses++;
        this.#changed();
        return { ok: true, message: outcome.report.on ? LOOP_SET.on : LOOP_SET.off };
    }
    async setLoopReads(server: string, on: boolean): Promise<CommandResult> {
        const outcome = await this.#change({ op: 'set_loop_reads', server, on });
        if (typeof outcome === 'string')
            return { ok: false, message: outcome };
        if (outcome.result !== 'loop')
            return { ok: false, message: this.#says(outcome) };
        this.#loop = this.#loopOf(outcome.report);
        this.#changed();
        const name = serverNamed(server);
        return { ok: true, message: on ? `${name} may be given all your messages now: by the memory loop, and when the agent searches what you’ve said.` : `${name} is given only the messages you sent it: by the memory loop, and when the agent searches what you’ve said.` };
    }
    async runLoop(ended: (words: string) => void): Promise<CommandResult> {
        const outcome = await this.#change({ op: 'run_loop' });
        if (typeof outcome === 'string')
            return { ok: false, message: outcome };
        if (outcome.result !== 'loop')
            return { ok: false, message: this.#says(outcome) };
        this.#loop = this.#loopOf(outcome.report);
        this.#changed();
        this.#presses++;
        if (!outcome.report.on)
            return { ok: false, message: LOOP_NOW.off };
        this.#lookAgain({ press: this.#presses, ended }, outcome.report, MOST_LOOKS);
        return { ok: true, message: LOOP_NOW.on };
    }
    /** Asks for the report, `left` times at most, until it's of a later try than `last`'s that read everything: the page the owner pressed on says what that did, or that it came to nothing (#1539), and shows what's kept now. One that left something is followed by another, and so is a failed one that's tried again at once. Then `ended` is told how it did, once: by `seen`, the last such report, or that none came. */
    #lookAgain(by: {
        readonly press: number;
        readonly ended: (words: string) => void;
    }, last: LoopReport, left: number, seen?: LoopReport): void {
        setTimeout(() => {
            if (by.press !== this.#presses)
                return;
            void this.#ask({ op: 'loop' }).then(outcome => {
                if (by.press !== this.#presses)
                    return;
                const report = outcome?.result === 'loop' && isOfALaterTry(outcome.report, last) ? outcome.report : undefined;
                if (report !== undefined) {
                    this.#loop = this.#loopOf(report);
                    this.#changed();
                    void this.#moved();
                }
                const failed = report?.failed ?? null;
                const goesOn = failed === null ? report === undefined || report.more === true : failed.again === 'soon';
                const newest = report ?? seen;
                if (left > 1 && goesOn)
                    this.#lookAgain(by, report ?? last, left - 1, newest);
                else
                    by.ended(newest === undefined ? NOT_TIDIED_YET : nothingCameSaid(newest, this.#now()) ?? loopSaid(newest, this.#now()));
            });
        }, LOOK_EVERY);
    }
    memoryDocument(): MemoryDocumentView {
        return this.#document;
    }
    /** The owner's memory as one document, as the broker makes it (WO-059): read each time it's opened. */
    async readDocument(): Promise<MemoryDocumentView> {
        const reply = await this.#client.request(this.#nextId(), { action: 'manage_memory', op: { op: 'document' } });
        const outcome = reply.kind === 'answered' && reply.result.result === 'memory' ? reply.result.outcome : undefined;
        if (reply.kind === 'unknown' && reply.tooLong)
            this.#document = { kind: 'too_long' };
        else
            this.#document = outcome?.result === 'document' ? { kind: 'read', text: outcome.text, version: outcome.version } : { kind: outcome?.result === 'off' ? 'off' : 'failed' };
        this.#changed();
        return this.#document;
    }
    /**
     * All of it, from the list (#1602). What's kept or corrected meanwhile comes
     * first in the list, before the pages still to come: when its first page is
     * another by the end, all of it is read once more, and when it is again,
     * it isn't read. One restored meanwhile has its old place, on a page that
     * may have been read: that isn't seen here.
     */
    async readAll(): Promise<MemoryReading> {
        for (let reading = 0; reading < 2; reading++) {
            const { outcome, all, unreadable } = await this.#pages(() => true);
            if (outcome?.result !== 'listed')
                return { kind: outcome?.result === 'off' ? 'off' : 'failed' };
            const now = await this.#ask({ op: 'list' });
            if (now?.result !== 'listed' || JSON.stringify(now.kept) === JSON.stringify(all.slice(0, now.kept.length)))
                return { kind: 'read_only', text: fileOf(all), unreadable };
        }
        return { kind: 'failed' };
    }
    newest(): string | null {
        return this.#newest;
    }
    /** The owner's edit of the MEMORY file, saved or previewed by the broker (WO-059 slice 2). */
    async saveDocument(text: string, version: string, confirm: boolean): Promise<MemorySave> {
        const reply = await this.#client.request(this.#nextId(), { action: 'manage_memory', op: { op: 'save_document', text, version, confirm } });
        if (reply.kind === 'unknown' && reply.tooLong)
            return { kind: 'failed', message: reply.detail, tooLong: true };
        const outcome = this.#changedBy(reply);
        if (typeof outcome === 'string')
            return { kind: 'failed', message: outcome };
        switch (outcome.result) {
            case 'would_save':
                return { kind: 'would', kept: outcome.kept, changed: outcome.changed, forgotten: outcome.forgotten };
            case 'saved': {
                this.#document = { kind: 'read', text: outcome.text, version: outcome.version };
                await this.#moved();
                const messages = outcome.forgotten === 0 ? '' : this.#went(outcome);
                return { kind: 'saved', kept: outcome.kept, changed: outcome.changed, forgotten: outcome.forgotten, text: outcome.text, version: outcome.version, ...(messages === '' ? {} : { messages }) };
            }
            case 'changed_since':
                this.#document = { kind: 'read', text: outcome.text, version: outcome.version };
                // Some of a confirmed one may be made: the page is read again.
                if (confirm)
                    await this.#moved();
                else
                    this.#changed();
                return { kind: 'changed_since', text: outcome.text, version: outcome.version };
            case 'not_saved':
                return { kind: 'not_saved', bullet: outcome.bullet, reason: outcome.reason };
            default:
                return { kind: 'failed', message: this.#says(outcome), answered: true };
        }
    }
    /** The memory loop's report, in the page's words. */
    #loopOf(report: LoopReport): MemoryLoopView {
        const elsewhere = elsewhereSaid(report);
        const server = this.#server = report.server ?? null;
        const on = report.reads_all === true;
        const reads = server !== null && (on || elsewhere !== null) ? { server, name: serverNamed(server), on } : null;
        const left = (report.left ?? []).toReversed().map(each => ({
            why: LEFT[each.why],
            day: typeof each.at === 'number' ? dayOf(each.at) : null,
            message: each.message ?? null,
            words: null,
        }));
        return { kind: 'read', on: report.on, said: loopSaid(report, this.#now()), nothing: nothingCameSaid(report, this.#now()), elsewhere, left, reads };
    }
    async showLeft(id: string): Promise<CommandResult> {
        return await this.#said.show(id);
    }
    /** What the memory loop last did, as the broker says it (WO-058). */
    async #readLoop(): Promise<void> {
        const outcome = await this.#ask({ op: 'loop' });
        this.#loop = outcome?.result === 'loop' ? this.#loopOf(outcome.report) : { kind: outcome?.result === 'off' ? 'off' : 'failed' };
        this.#changed();
    }
    async setMode(automatic: boolean): Promise<CommandResult> {
        const outcome = await this.#change({ op: 'set_mode', mode: automatic ? 'automatic' : 'ask' });
        if (typeof outcome === 'string')
            return { ok: false, message: outcome };
        if (outcome.result !== 'mode')
            return { ok: false, message: this.#says(outcome) };
        this.#mode = outcome.mode;
        this.#changed();
        return { ok: true, message: MODE_SET[outcome.mode] };
    }
    /** The mode as the broker says it: unchanged when it couldn't be read. */
    async #readMode(): Promise<void> {
        const outcome = await this.#ask({ op: 'mode' });
        const mode = outcome?.result === 'mode' ? outcome.mode : outcome?.result === 'off' ? 'off' : undefined;
        if (mode === undefined || mode === this.#mode)
            return;
        this.#mode = mode;
        this.#changed();
    }
    /**
     * An approval decided may keep something, and the broker's notice says
     * once it has: read again on either.
     */
    observe(event: UiEvent): void {
        const body = event.body;
        // What the agent forgot is read again once the page has read it (WO-068).
        if (body.kind === 'confirmation_decided' || (body.kind === 'chat_message' && body.author === 'system'))
            void this.#moved().then(() => this.#forgotten.kind === 'unread' ? undefined : this.#readForgotten());
    }
    /** What's kept has changed, or may have: listed again, and measured again once a page has shown how much there is (#526). */
    async #moved(): Promise<void> {
        await this.refresh();
        if (this.#usage.kind !== 'unread')
            await this.#readUsage();
    }
    /**
     * What's kept, as the broker lists it. Not read, what was last read
     * stays, said as such (#835); memory off on this install, nothing is.
     */
    async refresh(): Promise<void> {
        const asked = ++this.#asked;
        const { outcome, all, inChats, unreadable } = await this.#pages(() => asked === this.#asked);
        // A later read has begun: it says what's kept now.
        if (asked !== this.#asked)
            return;
        if (outcome?.result !== 'listed') {
            const listed = outcome?.result === 'off' ? 'off' : 'failed';
            if (listed === this.#listed)
                return;
            this.#listed = listed;
            if (listed === 'off') {
                this.#entries = [];
                this.#inChats = [];
                this.#unreadable = 0;
                this.#details = new Map();
                this.#newest = null;
            }
            this.#changed();
            return;
        }
        this.#listed = 'read';
        this.#fresh = true;
        this.#entries = all.map(entryOf);
        this.#inChats = inChats;
        this.#unreadable = unreadable;
        this.#details = new Map(all.map(kept => [kept.id, detailOf(kept)]));
        this.#newest = all.length === 0 ? null : dayOf(all.reduce((newest, kept) => Math.max(newest, kept.kept_at), 0));
        this.#changed();
    }
    /** Every page of what's kept, and the last answer: a list only when every page was read (#863). None when the list doesn't come to an end. Of the side chat `chatId`, or of what all chats share. Given up once it `isWanted` no more. */
    async #pages(isWanted: () => boolean, chatId?: string): Promise<{
        readonly outcome: KeptResult | undefined;
        readonly all: readonly Kept[];
        readonly inChats: readonly string[];
        readonly unreadable: number;
    }> {
        const all: Kept[] = [];
        const inChats: string[] = [];
        let unreadable = 0;
        const of = chatId === undefined ? {} : { chat_id: chatId };
        let outcome = await this.#ask({ op: 'list', ...of });
        for (let page = 1; outcome?.result === 'listed'; page++) {
            all.push(...outcome.kept);
            inChats.push(...outcome.in_chats ?? []);
            unreadable += outcome.unread ?? 0;
            if (!isWanted() || outcome.next === undefined || outcome.next === null)
                break;
            // A page that names a next one has a memory at least.
            if (outcome.kept.length === 0 || page === MOST_PAGES)
                return { outcome: undefined, all, inChats, unreadable };
            outcome = await this.#ask({ op: 'list', after: outcome.next, ...of });
        }
        return { outcome, all, inChats, unreadable };
    }
    async forget(id: string): Promise<CommandResult> {
        const outcome = await this.#change({ op: 'forget', id });
        if (typeof outcome === 'string')
            return { ok: false, message: outcome };
        if (outcome.result === 'forgotten' || outcome.result === 'not_found')
            await this.#moved();
        if (outcome.result !== 'forgotten')
            return { ok: false, message: this.#says(outcome) };
        return { ok: true, message: [FORGOTTEN, this.#went(outcome)].filter(words => words !== '').join(' ') };
    }
    /** The owner's messages went with what was forgotten, or stayed: it's in the page's words, and what stayed is on the page. */
    #went(went: Went): string {
        this.#forgot();
        this.#said.stayed(went.alike ?? 0, went.stayed ?? []);
        return wentSaid(went);
    }
    /** A change's answer, or a sentence when there was none, or another. */
    async #change(op: KeptOp): Promise<Changed | string> {
        return this.#changedBy(await this.#client.request(this.#nextId(), { action: 'manage_memory', op }));
    }
    #changedBy(reply: Reply): Changed | string {
        if (reply.kind !== 'answered')
            return reply.detail;
        const result = reply.result;
        if (result.result === 'refused')
            return REFUSED;
        if (result.result !== 'memory' || result.outcome.result === 'listed')
            return UNEXPECTED;
        return result.outcome;
    }
    #says(outcome: Changed): string {
        switch (outcome.result) {
            case 'not_found':
            case 'off':
            case 'failed':
                return SAID[outcome.result];
            case 'forgotten':
            case 'confirmed':
            case 'mode':
            case 'loop':
            case 'document':
            case 'would_save':
            case 'saved':
            case 'changed_since':
            case 'not_saved':
            case 'usage':
            case 'recently_forgotten':
            case 'restored':
                return UNEXPECTED;
        }
    }
    /** Load the list, then whether memory is automatic, each time the connection opens; and how much there is, once a page has asked. */
    #watch(): void {
        const ready = this.#client.connection().kind === 'ready';
        if (ready && !this.#ready) {
            // What the last connection couldn't, this one may.
            if (this.#listed === 'failed')
                this.#listed = 'unread';
            void this.retry().then(() => this.#shown ? this.measure() : undefined);
        }
        if (!ready)
            this.#fresh = false;
        this.#ready = ready;
    }
    async #ask(op: KeptOp): Promise<KeptResult | undefined> {
        const reply = await this.#client.request(this.#nextId(), { action: 'manage_memory', op });
        this.#refused = reply.kind === 'answered' && reply.result.result === 'refused' ? refusalOf(reply.result.reason) : null;
        return reply.kind === 'answered' && reply.result.result === 'memory' ? reply.result.outcome : undefined;
    }
}
