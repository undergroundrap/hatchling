// What the owner wrote in earlier conversations (WO-081), over the broker's
// `manage_said`: a page at a time, the newest first. The broker keeps it
// sealed, finds what's looked for and deletes; this shows what it answered. An
// answer that never came, or was another, is never said to be a deletion.
import type { CommandResult } from '../../protocol/models.js';
import type { ListView } from '../../session/kept-lists.js';
import type { SaidAlike, SaidFound, SaidKeeping, SaidMessage, SaidPort } from '../../session/said.js';
import { messagesOf, sentIn } from '../../session/said.js';
import type { Saver } from './agent-files.js';
import { saveBytes } from './agent-files.js';
import { appChat } from './chat-id.js';
import type { LiveClient } from './client.js';
import { sizeOf } from './memory.js';
import type { SaidKept, SaidOp, SaidResult, UiEvent } from './protocol/generated.js';
const REFUSED = 'This connection may not read or change what you’ve said.';
const UNEXPECTED = 'Hatchling answered with something else, so nothing is confirmed. Check what you’ve said again.';
const OFF = 'Hatchling keeps nothing you’ve said on this install.';
const NOT_READ = 'Hatchling couldn’t read what you’ve said. Its log says why.';
const NOTHING_SAVED = 'Nothing was saved.';
type Listed = Extract<SaidResult, {
    readonly result: 'listed';
}>;
/** What each change is answered: done, and not done. */
const FORGOTTEN = 'Deleted for good.';
const NOT_THERE = 'That message was no longer kept.';
const NOT_FORGOTTEN = 'Hatchling couldn’t delete that message, so it may still be kept. Its log says why.';
const ALL_FORGOTTEN = 'Everything you’ve said is deleted for good.';
const NOT_ALL_FORGOTTEN = 'Hatchling couldn’t delete everything, so some of it may still be kept. Its log says why.';
const KEPT = {
    on: 'On: what you write from now on is kept, so the agent can find it later.',
    off: 'Off: what was kept is deleted for good, and what you write from now on isn’t kept for later.',
} as const;
const NOT_KEPT = {
    on: 'Hatchling couldn’t turn this on. Its log says why.',
    off: 'Hatchling couldn’t do all of that, so some of what you’ve said may still be kept. Its log says why.',
} as const;
const dayOf = (secs: number): string => new Date(secs * 1000).toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' });
const timeOf = (secs: number): string => new Date(secs * 1000).toLocaleString(undefined, { month: 'short', day: 'numeric', year: 'numeric', hour: 'numeric', minute: '2-digit' });
/** A message as the page shows it. */
export function messageOf(kept: SaidKept): SaidMessage {
    return { id: kept.id, day: dayOf(kept.at), words: kept.text, isPasted: kept.pasted === true, isCut: kept.cut === true, chatId: appChat(kept.chat_id) };
}
/** A message as the file of all of them has it: `chats` are those there are, for the name of the one it was sent in. */
export function writtenOf(kept: SaidKept, chats: Parameters<typeof sentIn>[0] = []): string {
    const { isPasted, isCut, chatId } = messageOf(kept);
    const said = [timeOf(kept.at), sentIn(chats, chatId), isPasted ? 'pasted, so perhaps someone else’s words' : '', isCut ? 'only its start and end were kept' : ''].filter(words => words !== '').join(' · ');
    return `\n---- ${said}\n\n${kept.text}\n`;
}
export class LiveSaid implements SaidPort {
    readonly #client: LiveClient;
    readonly #changed: () => void;
    readonly #nextId: () => string;
    readonly #save: Saver;
    readonly #now: () => number;
    readonly #chats: () => Parameters<typeof sentIn>[0];
    #listed: ListView = 'unread';
    #detail = '';
    #keeping: SaidKeeping | null = null;
    #found: SaidFound | null = null;
    /** What gives the page after those found. */
    #next: string | null = null;
    #wanted = '';
    #alike: SaidAlike | null = null;
    /** Reads begun: the last one says what's so, and one it overtook nothing. */
    #reads = 0;
    /** What each message says that the memory page asked for by itself, by its id: gone with the message. */
    readonly #shown = new Map<string, string>();
    #isReadingMore = false;
    #isDownloading = false;
    /** Whether the page that lists them is open. */
    #isOpen = false;
    #isReady = false;
    constructor(client: LiveClient, changed: () => void, nextId: () => string, save: Saver = saveBytes, now: () => number = () => Date.now() / 1000, chats: () => Parameters<typeof sentIn>[0] = () => []) {
        this.#client = client;
        this.#changed = changed;
        this.#nextId = nextId;
        this.#save = save;
        this.#now = now;
        this.#chats = chats;
        client.subscribe(() => this.#watch());
    }
    listed(): ListView {
        return this.#listed;
    }
    detail(): string {
        return this.#detail;
    }
    keeping(): SaidKeeping | null {
        return this.#keeping;
    }
    found(): SaidFound | null {
        return this.#found;
    }
    wanted(): string {
        return this.#wanted;
    }
    alike(): SaidAlike | null {
        return this.#alike;
    }
    isDownloading(): boolean {
        return this.#isDownloading;
    }
    async opened(): Promise<void> {
        this.#isOpen = true;
        this.#wanted = '';
        await this.measure();
    }
    left(): void {
        this.#isOpen = false;
        this.#alike = null;
    }
    async measure(): Promise<void> {
        if (this.#isReady)
            await this.retry();
    }
    async find(words: string): Promise<void> {
        const wanted = words.trim();
        if (wanted === this.#wanted)
            return;
        this.#wanted = wanted;
        await this.retry();
    }
    /** The first page, and as many after it as were read before: what the owner went down to stays there. */
    async retry(): Promise<void> {
        const read = ++this.#reads;
        const find = this.#wanted;
        const depth = this.#found?.find === find ? this.#found.messages.length : 0;
        let page = await this.#page(find, null);
        if (read !== this.#reads)
            return;
        if (typeof page === 'string') {
            this.#listed = page === OFF ? 'off' : 'failed';
            this.#detail = page;
            if (page === OFF) {
                this.#keeping = null;
                this.#found = null;
            }
            this.#changed();
            return;
        }
        const { on, count, since, full } = page;
        let isSomeUnread = page.unread === true;
        const messages = page.messages.map(messageOf);
        let next = page.next ?? null;
        while (next !== null && messages.length < depth) {
            page = await this.#page(find, next);
            if (read !== this.#reads)
                return;
            // What can't be read again is there to ask for, as more.
            if (typeof page === 'string')
                break;
            messages.push(...page.messages.map(messageOf));
            isSomeUnread ||= page.unread === true;
            next = page.next ?? null;
        }
        const counted = count ?? messages.length;
        this.#listed = 'read';
        this.#detail = '';
        this.#keeping = {
            isOn: on,
            count: find === '' ? counted : this.#keeping?.count ?? null,
            since: since === undefined || since === null ? null : dayOf(since),
            isFull: full === true,
            isSomeUnread,
        };
        this.#found = { find, count: counted, messages, hasMore: next !== null };
        this.#next = next;
        this.#changed();
    }
    async more(): Promise<CommandResult> {
        const found = this.#found, next = this.#next;
        if (found === null || next === null || this.#isReadingMore)
            return { ok: true, message: '' };
        const read = this.#reads;
        this.#isReadingMore = true;
        const page = await this.#page(found.find, next);
        this.#isReadingMore = false;
        // One deleted meanwhile is gone from those read, not from `found`.
        const now = this.#found;
        // They were read anew meanwhile, from the first on.
        if (read !== this.#reads || now === null)
            return { ok: true, message: '' };
        if (typeof page === 'string')
            return { ok: false, message: page };
        this.#next = page.next ?? null;
        this.#found = { ...now, messages: [...now.messages, ...page.messages.map(messageOf)], hasMore: this.#next !== null };
        this.#changed();
        return { ok: true, message: '' };
    }
    async forget(id: string): Promise<CommandResult> {
        const outcome = await this.#ask({ op: 'forget', id });
        if (typeof outcome === 'string')
            return await this.#unsure(outcome);
        if (outcome.result === 'forgotten' || outcome.result === 'not_found') {
            this.#gone(id);
            return outcome.result === 'forgotten' ? { ok: true, message: FORGOTTEN } : { ok: false, message: NOT_THERE };
        }
        return await this.#unsure(this.#says(outcome, NOT_FORGOTTEN));
    }
    async forgetAll(): Promise<CommandResult> {
        const outcome = await this.#ask({ op: 'forget_all' });
        if (typeof outcome === 'string')
            return await this.#unsure(outcome);
        if (outcome.result !== 'forgotten')
            return await this.#unsure(this.#says(outcome, NOT_ALL_FORGOTTEN));
        this.#emptied(this.#keeping?.isOn ?? true);
        return { ok: true, message: ALL_FORGOTTEN };
    }
    async keep(on: boolean): Promise<CommandResult> {
        const outcome = await this.#ask({ op: 'keep', on });
        if (typeof outcome === 'string')
            return await this.#unsure(outcome);
        if (outcome.result !== 'kept')
            return await this.#unsure(this.#says(outcome, on ? NOT_KEPT.on : NOT_KEPT.off));
        if (outcome.on)
            await this.retry();
        else
            this.#emptied(false);
        return { ok: true, message: outcome.on ? KEPT.on : KEPT.off };
    }
    async download(): Promise<CommandResult> {
        if (this.#isDownloading)
            return { ok: true, message: '' };
        this.#isDownloading = true;
        this.#changed();
        try {
            return await this.#downloaded();
        }
        finally {
            this.#isDownloading = false;
            this.#changed();
        }
    }
    /** All of them, a page after the other, in one file. One page that can't be read, and nothing is saved: a file with a part of them would pass for all. */
    async #downloaded(): Promise<CommandResult> {
        const encoder = new TextEncoder(), chats = this.#chats();
        const parts: Uint8Array[] = [];
        let count = 0, size = 0, isSomeUnread = false;
        let after: string | null = null;
        do {
            const page: Listed | string = await this.#page('', after);
            if (typeof page === 'string')
                return { ok: false, message: `${page} ${NOTHING_SAVED}` };
            const next: string | null = page.next ?? null;
            // More are said to come, and none did: it would never end.
            if (next !== null && (page.messages.length === 0 || next === after))
                return { ok: false, message: `${UNEXPECTED} ${NOTHING_SAVED}` };
            const part = encoder.encode(page.messages.map(kept => writtenOf(kept, chats)).join(''));
            parts.push(part);
            size += part.length;
            count += page.messages.length;
            isSomeUnread ||= page.unread === true;
            after = next;
        } while (after !== null);
        if (count === 0)
            return { ok: false, message: isSomeUnread ? `Hatchling couldn’t read any of it. ${NOTHING_SAVED}` : `There’s nothing to download. ${NOTHING_SAVED}` };
        const now = this.#now();
        const missing = isSomeUnread ? 'Some of your messages couldn’t be read, so they aren’t in it.' : '';
        const head = `What you’ve said to Hatchling: ${messagesOf(count)}, the newest first, as of ${timeOf(now)}.\n${missing === '' ? '' : `${missing}\n`}`;
        const name = `hatchling-what-you-said-${new Date(now * 1000).toISOString().slice(0, 10)}.txt`;
        this.#save([encoder.encode(head), ...parts], name);
        return { ok: true, message: `Gave your browser ${name}, ${messagesOf(count)}, ${sizeOf(size)}, to save. It isn’t encrypted: keep it somewhere safe.${missing === '' ? '' : ` ${missing}`}` };
    }
    isAny(): boolean {
        return (this.#keeping?.count ?? 0) > 0;
    }
    /** What the message `id` says, once it was asked for and as long as it's there; null before. */
    shown(id: string): string | null {
        return this.#shown.get(id) ?? null;
    }
    /** Reads the message `id` alone: the first of the page after the one that would come before it. */
    async show(id: string): Promise<CommandResult> {
        const number = /^said\/(\d{1,19})$/u.exec(id)?.[1];
        if (number === undefined)
            return { ok: false, message: NOT_THERE };
        const page = await this.#page('', `said/${BigInt(number) + 1n}`);
        if (typeof page === 'string')
            return { ok: false, message: page };
        const message = page.messages.find(each => each.id === id);
        if (message === undefined)
            return { ok: false, message: NOT_THERE };
        this.#shown.set(id, message.text);
        this.#changed();
        return { ok: true, message: '' };
    }
    /** The owner forgot a memory: `count` messages that mention it or a part of it stayed, `messages` the newest of them. */
    stayed(count: number, messages: readonly SaidKept[]): void {
        this.#alike = count === 0 ? null : { count, messages: messages.map(messageOf) };
        // Which went isn't said.
        this.#shown.clear();
        void this.#again();
    }
    /**
     * Hatchling says in the chat what it did, and deleting a message once the
     * owner approved it is among that: read again while the page is open.
     */
    observe(event: UiEvent): void {
        const body = event.body;
        if (body.kind === 'chat_message' && body.author === 'system') {
            this.#shown.clear();
            void this.#again();
        }
    }
    async #again(): Promise<void> {
        if (this.#isOpen)
            await this.measure();
    }
    /** What was asked may be done or not: what there is now says. */
    async #unsure(message: string): Promise<CommandResult> {
        await this.measure();
        return { ok: false, message };
    }
    /** `id` is no longer kept. */
    #gone(id: string): void {
        const found = this.#found, keeping = this.#keeping, alike = this.#alike;
        this.#shown.delete(id);
        if (alike?.messages.some(message => message.id === id) === true)
            this.#alike = alike.count === 1 ? null : { count: alike.count - 1, messages: alike.messages.filter(message => message.id !== id) };
        // One of those that stayed may be further down than was read.
        if (found === null || keeping === null || !found.messages.some(message => message.id === id)) {
            void this.#again();
            return;
        }
        this.#found = { ...found, count: found.count - 1, messages: found.messages.filter(message => message.id !== id) };
        this.#keeping = { ...keeping, count: keeping.count === null ? null : keeping.count - 1 };
        this.#changed();
    }
    /** There are none now. A read begun before says nothing. */
    #emptied(isOn: boolean): void {
        this.#reads++;
        this.#shown.clear();
        this.#listed = 'read';
        this.#wanted = '';
        this.#next = null;
        this.#alike = null;
        this.#keeping = { isOn, count: 0, since: null, isFull: false, isSomeUnread: false };
        this.#found = { find: '', count: 0, messages: [], hasMore: false };
        this.#changed();
    }
    /** A page of those that have the words `find`, or a sentence when it couldn't be read. */
    async #page(find: string, after: string | null): Promise<Listed | string> {
        const outcome = await this.#ask({ op: 'list', ...(find === '' ? {} : { find }), ...(after === null ? {} : { after }) });
        if (typeof outcome === 'string')
            return outcome;
        return outcome.result === 'listed' ? outcome : this.#says(outcome, NOT_READ);
    }
    /** What an answer that isn't what was asked for says; `failed`, when it couldn't be done. */
    #says(outcome: SaidResult, failed: string): string {
        return outcome.result === 'off' ? OFF : outcome.result === 'failed' ? failed : UNEXPECTED;
    }
    /** The broker's answer to `op`, or a sentence when there was none. */
    async #ask(op: SaidOp): Promise<SaidResult | string> {
        const reply = await this.#client.request(this.#nextId(), { action: 'manage_said', op });
        if (reply.kind !== 'answered')
            return reply.detail;
        if (reply.result.result === 'refused')
            return REFUSED;
        return reply.result.result === 'said' ? reply.result.outcome : UNEXPECTED;
    }
    /** Read again as the connection opens, while the page is open. */
    #watch(): void {
        const isReady = this.#client.connection().kind === 'ready';
        const isBack = isReady && !this.#isReady;
        this.#isReady = isReady;
        if (isBack)
            void this.#again();
    }
}
