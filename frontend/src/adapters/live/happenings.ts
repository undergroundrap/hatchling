// What happened while the owner was away, for the Notifications page, from what
// the broker already says: its notices of scheduled runs, its activity log, the
// Library's list and the Feed page's. Nothing is asked for here, and nothing is
// guessed: a run whose schedule is gone has no name, and no line says a thing
// went well when the broker only said that it ended.
//
// The broker forgets which schedules ran when it stops; its log, the Library and
// the posts it keeps. It has no mark of what the owner has seen: this browser
// keeps the newest time it showed them, by the broker's clock and never its own.
//
// What the agent can bring about again and again, a file given or not, is one
// line a day, so that none of it pushes an answer cut short off the page.
import type { AgentFilesState } from '../../session/agent-files.js';
import type { FeedState } from '../../session/feed.js';
import type { Happening, HappeningPlace, HappeningsPort } from '../../session/happenings.js';
import { sizeWords } from '../../session/inbox.js';
import { givenThread, stoppedThread } from './activity.js';
import { BROKER_MAIN_CHAT } from './chat.js';
import { FEED_PAGE, postOf } from './feed.js';
import { IDEAS_PAGE } from './ideas.js';
import type { ActivityEvent, ChatMessage, FeedPost, FileOutEnded, ScheduleNotice, ScheduleSummary } from './protocol/generated.js';
import type { ScheduleNames } from './schedules.js';
import { jobOf } from './schedules.js';
import { count } from './text.js';
/** The most the page is given of each kind of what came as an event: the oldest go first. */
export const MAX_KEPT = 200;
/** The most files and folders of one day that are a line each. */
export const FILES_A_DAY = 3;
const KEY = 'hatchling-notifications-shown';
/** What a run's schedule is called once it's gone, as one that ran once is. */
const UNNAMED = 'It isn’t in your list any more, so its name isn’t known.';
const NOT_NAMED: Readonly<Record<ScheduleNames, string>> = {
    unread: 'Hatchling hasn’t read its name yet.',
    read: UNNAMED,
    failed: 'Hatchling couldn’t read its name.',
    off: 'Scheduled work is off, so its name isn’t known.',
};
/** Why a file didn't reach the owner, and why several didn't; one that did is the Library's to list. */
const NOT_GIVEN: Readonly<Record<Exclude<FileOutEnded, 'offered'>, {
    readonly one: string;
    readonly more: string;
}>> = {
    withheld: { one: 'It held a secret Hatchling keeps, so it wasn’t given to you.', more: 'They held a secret Hatchling keeps, so they weren’t given to you.' },
    unchecked: { one: 'Hatchling couldn’t check it for secrets, so it wasn’t given to you.', more: 'Hatchling couldn’t check them for secrets, so they weren’t given to you.' },
    refused: { one: 'Hatchling didn’t give it, and told the agent why.', more: 'Hatchling didn’t give them, and told the agent why.' },
};
/** Where it's all read from: what the app already has. */
export interface HappeningSources {
    files(): AgentFilesState;
    feed(): FeedState;
    /** The Feed page's posts, as the broker keeps them. */
    posts(): readonly FeedPost[];
    summaries(): readonly ScheduleSummary[];
    /** Whether those are all the schedules there are. */
    named(): ScheduleNames;
    /** Which of the lists were read since the app connected: any other says what was so before. */
    fresh(): {
        readonly files: boolean;
        readonly feed: boolean;
    };
}
/** A schedule, as it was last listed. */
interface Known {
    readonly name: string;
    readonly channel: string;
}
/** What came of a kind in a day, on the owner's calendar, however often: one line, with the last time and how many. */
interface Often<About> {
    readonly at: string;
    /** Each one's own number or name, by the broker: a replay says one again, and it's counted once. */
    readonly each: ReadonlySet<string>;
    /** The last one's. */
    readonly about: About;
}
interface Ended {
    readonly schedule: string;
    readonly failed: boolean;
}
interface NotGiven {
    readonly ended: Exclude<FileOutEnded, 'offered'>;
    readonly run: string;
}
/** A list, and the newest time in it: found once for each list read. */
interface Newest {
    readonly of: unknown;
    readonly at: number;
}
/** The newest of `times` that is one: 0 when none is. */
const newestOf = (times: readonly string[]): number => times.reduce((newest, time) => Math.max(newest, Date.parse(time) || 0), 0);
const dayAt = (at: string): string => new Date(at).toDateString();
/** The time this browser last showed the owner, in milliseconds by the broker's clock; none when it kept none. */
function remembered(): number | null {
    try {
        const kept = window.localStorage.getItem(KEY);
        return kept !== null && /^\d{1,15}$/.test(kept) ? Number(kept) : null;
    }
    catch {
        return null;
    }
}
function remember(at: number): void {
    try {
        window.localStorage.setItem(KEY, String(at));
    }
    catch {
        // This browser keeps nothing: it's remembered until the page is loaded again.
        return;
    }
}
/** Where the result of a schedule's run went. */
function placeOf(channel: string): HappeningPlace {
    return channel === BROKER_MAIN_CHAT ? { page: 'chat', item: '' } : channel === IDEAS_PAGE ? { page: 'ideas', item: '' } : { page: 'schedule', item: '' };
}
export class LiveHappenings implements HappeningsPort {
    readonly #sources: HappeningSources;
    /** Each schedule the list ever named while this page is open: one that runs once is gone from it as it ends. */
    readonly #known = new Map<string, Known>();
    readonly #ended = new Map<string, Often<Ended>>();
    readonly #heldBack = new Map<string, Often<string>>();
    readonly #notGiven = new Map<string, Often<NotGiven>>();
    readonly #kept = new Map<string, Happening>();
    /** The Library's list as last read: one that can't be read again still says what it said. */
    #files: Extract<AgentFilesState, {
        kind: 'read';
    }> | null = null;
    /** The newest of what came as an event, a run's end aside: which of those are listed depends on their schedule. */
    #newestSaid = 0;
    #newestFile: Newest = { of: null, at: 0 };
    #newestPost: Newest = { of: null, at: 0 };
    /** The newest the owner was shown, and what it was as they opened the page. */
    #shown = remembered();
    #since = this.#shown;
    constructor(sources: HappeningSources) {
        this.#sources = sources;
    }
    /** A scheduled run ended, by the event `seq`. One that only started says nothing yet, and a post that was written is its own line. */
    scheduled(notice: ScheduleNotice, at: string, seq: number): void {
        this.#learn();
        if (notice.outcome === 'completed' || notice.outcome === 'failed')
            this.#again(this.#ended, `${notice.outcome}:${notice.schedule_id}`, at, String(seq), { schedule: notice.schedule_id, failed: notice.outcome === 'failed' });
    }
    activity(event: ActivityEvent): void {
        if (event.event === 'run_interrupted')
            this.#note({ id: event.event_id, at: event.ts, kind: 'stopped', title: 'An answer was cut short', detail: 'Hatchling stopped before it was done. Nothing was run again.', opens: { page: 'activity', item: stoppedThread(event.event_id) } });
        if (event.event === 'run_summary' && !event.chat && event.model_calls_refused > 0)
            this.#said(this.#heldBack, 'held-back', event, event.event_id);
        if (event.event === 'file_out' && event.ended !== 'offered')
            this.#said(this.#notGiven, `not-given:${event.ended}`, event, { ended: event.ended, run: event.run_id });
    }
    /** An answer that stopped at a limit: what was asked may not be done. */
    chat(message: ChatMessage, at: string): void {
        if (message.out_of_steps === true && message.chat_id === BROKER_MAIN_CHAT)
            this.#note({ id: message.message_id, at, kind: 'stopped', title: 'An answer stopped at a limit', detail: 'What you asked may not be finished.', opens: { page: 'chat', item: message.message_id } });
    }
    items(): readonly Happening[] {
        this.#learn();
        return [...this.#kept.values(), ...this.#runs(), ...this.#limited(), ...this.#lost(), ...this.#given(), ...this.#posts()]
            .filter(item => Number.isFinite(Date.parse(item.at)))
            .sort((a, b) => Date.parse(b.at) - Date.parse(a.at));
    }
    missing(): readonly string[] {
        return [
            ...(this.#sources.files().kind === 'failed' ? ['the files the agent gave you'] : []),
            ...(this.#sources.feed().kind === 'failed' ? ['your feed'] : []),
            ...(this.#sources.named() === 'failed' ? ['your schedules'] : []),
        ];
    }
    read(): boolean {
        const { files, feed } = this.#sources.fresh();
        return (files || this.#sources.files().kind === 'failed') && (feed || this.#sources.feed().kind === 'failed') && this.#sources.named() !== 'unread';
    }
    opened(): void {
        this.shownElsewhere();
        this.#since = this.#shown;
    }
    isNew(item: Happening): boolean {
        return this.#since !== null && Date.parse(item.at) > this.#since;
    }
    shown(): void {
        // Until every list is in, something older that comes with the next would be taken for seen.
        if (!this.read() || this.missing().length > 0)
            return;
        // Another tab may have shown them something newer: the time never goes back.
        const kept = remembered();
        const at = Math.max(this.#shown ?? 0, kept ?? 0, this.#newest());
        this.#shown = at;
        if (at !== kept)
            remember(at);
    }
    shownElsewhere(): boolean {
        const [was, kept] = [this.#shown, remembered()];
        if (kept === null || (was !== null && kept <= was))
            return false;
        this.#shown = kept;
        return true;
    }
    /** Asked with every redraw: it takes the newest time alone, and puts nothing in order. */
    waiting(): boolean {
        return this.#shown !== null && this.#newest() > this.#shown;
    }
    /** The time of the newest thing listed: 0 with none. */
    #newest(): number {
        this.#learn();
        const files = this.#library();
        if (files !== null && files !== this.#newestFile.of)
            this.#newestFile = { of: files, at: newestOf([...files.files, ...files.folders].map(({ keptAt }) => keptAt)) };
        const posts = this.#sources.posts();
        if (posts !== this.#newestPost.of)
            this.#newestPost = { of: posts, at: newestOf(posts.map(post => post.written_at)) };
        return Math.max(this.#newestSaid, this.#newestFile.at, this.#newestPost.at, newestOf([...this.#ended.values()].filter(run => this.#isListed(run)).map(({ at }) => at)));
    }
    #learn(): void {
        for (const summary of this.#sources.summaries())
            this.#known.set(summary.id, { name: jobOf(summary).title, channel: summary.channel });
    }
    #note(happening: Happening): void {
        this.#newestSaid = Math.max(this.#newestSaid, newestOf([happening.at]));
        this.#keep(this.#kept, happening.id, happening);
    }
    /** One more in the activity log of what `kind` says today. */
    #said<About>(kept: Map<string, Often<About>>, kind: string, event: ActivityEvent, about: About): void {
        this.#newestSaid = Math.max(this.#newestSaid, newestOf([event.ts]));
        this.#again(kept, kind, event.ts, event.event_id, about);
    }
    /** One more of what `kind` says today, the one `name`: a replay of one that was counted says nothing new. */
    #again<About>(kept: Map<string, Often<About>>, kind: string, at: string, name: string, about: About): void {
        const id = `${kind}:${dayAt(at)}`;
        const so = kept.get(id);
        if (so?.each.has(name))
            return;
        const isLast = so === undefined || Date.parse(at) >= Date.parse(so.at);
        this.#keep(kept, id, { ...(isLast ? { at, about } : so), each: new Set([...so?.each ?? [], name]) });
    }
    /** Keeps `value` as the last of them, once however often a replay says it, and no more than there's room for. */
    #keep<Value>(kept: Map<string, Value>, id: string, value: Value): void {
        kept.delete(id);
        kept.set(id, value);
        const [oldest] = kept.keys();
        if (kept.size > MAX_KEPT && oldest !== undefined)
            kept.delete(oldest);
    }
    /** Whether a run's end is a line: the post a Feed run wrote is. */
    #isListed({ about }: Often<Ended>): boolean {
        return about.failed || this.#known.get(about.schedule)?.channel !== FEED_PAGE;
    }
    #runs(): Happening[] {
        return [...this.#ended].filter(([, run]) => this.#isListed(run)).map(([id, { at, about, each }]) => {
            const known = this.#known.get(about.schedule);
            return {
                id,
                at,
                kind: about.failed ? 'unfinished' : 'ran',
                title: `${about.failed ? 'Scheduled work didn’t finish' : 'Scheduled work ran'}${each.size === 1 ? '' : `, ${each.size} times`}`,
                detail: known?.name ?? NOT_NAMED[this.#sources.named()],
                // What a failed run left is kept with the schedules. Where an unknown one's result went isn't known.
                opens: about.failed || known === undefined ? { page: 'schedule', item: '' } : placeOf(known.channel),
            };
        });
    }
    #limited(): Happening[] {
        return [...this.#heldBack].map(([id, { at, about, each }]) => ({ id, at, kind: 'stopped', title: 'Background work was held back', detail: `Hatchling held back calls to the model${each.size === 1 ? '' : ` in ${each.size} runs`}: a limit was reached, or couldn’t be read.`, opens: { page: 'activity', item: about } }));
    }
    #lost(): Happening[] {
        return [...this.#notGiven].map(([id, { at, about, each }]) => ({ id, at, kind: 'unfinished', title: each.size === 1 ? 'A file didn’t reach you' : `${each.size} files didn’t reach you`, detail: NOT_GIVEN[about.ended][each.size === 1 ? 'one' : 'more'], opens: { page: 'activity', item: givenThread(about.run) } }));
    }
    #library(): Extract<AgentFilesState, {
        kind: 'read';
    }> | null {
        const state = this.#sources.files();
        if (state.kind === 'read')
            this.#files = state;
        return this.#files;
    }
    /** What the agent gave, a line each, or one line for a day with many. */
    #given(): Happening[] {
        const list = this.#library();
        if (list === null)
            return [];
        const given = (id: string, at: string, title: string, name: string, size: string): {
            readonly name: string;
            readonly line: Happening;
        } => ({ name, line: { id: `given:${id}`, at, kind: 'file', title, detail: `${name} · ${size}`, opens: { page: 'library', item: id } } });
        const all = [
            ...list.files.map(file => given(file.id, file.keptAt, 'The agent gave you a file', file.name, sizeWords(file.bytes))),
            ...list.folders.map(folder => given(folder.id, folder.keptAt, 'The agent gave you a folder', folder.name, `${count(folder.files, 'file', 'files')}, ${sizeWords(folder.bytes)}`)),
        ].sort((a, b) => Date.parse(b.line.at) - Date.parse(a.line.at));
        const days = new Map<string, {
            readonly newest: Happening;
            readonly ones: typeof all;
        }>();
        for (const one of all) {
            const day = dayAt(one.line.at);
            const so = days.get(day) ?? { newest: one.line, ones: [] };
            so.ones.push(one);
            days.set(day, so);
        }
        return [...days].flatMap(([day, { newest, ones }]) => {
            if (ones.length <= FILES_A_DAY)
                return ones.map(({ line }) => line);
            const isFolders = list.folders.some(({ keptAt }) => dayAt(keptAt) === day);
            const names = ones.slice(0, FILES_A_DAY).map(({ name }) => name).join(', ');
            return [{ id: `given:${day}`, at: newest.at, kind: 'file', title: `The agent gave you ${ones.length} ${isFolders ? 'files and folders' : 'files'}`, detail: `${names} and ${ones.length - FILES_A_DAY} more`, opens: { page: 'library', item: '' } } satisfies Happening];
        });
    }
    #posts(): Happening[] {
        return this.#sources.posts().map(post => ({ id: `post:${post.post_id}`, at: post.written_at, kind: 'post', title: 'A new post in your feed', detail: postOf(post).title, opens: { page: 'feed', item: post.post_id } }));
    }
}
