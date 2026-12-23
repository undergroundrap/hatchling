// What happened while the owner was away, for the Notifications page, from what
// the broker already says: its notices of scheduled runs, its activity log, the
// Library's list and the Feed page's. Nothing is asked for here, and nothing is
// guessed: a run whose schedule is gone has no name, and no line says a thing
// went well when the broker only said that it ended.
//
// The broker forgets which schedules ran when it stops; its log, the Library and
// the posts it keeps. It has no mark of what the owner has seen: this browser
// keeps the newest time it showed them, by the broker's clock and never its own.
import type { AgentFilesState } from '../../session/agent-files.js';
import type { FeedState } from '../../session/feed.js';
import type { Happening, HappeningPlace, HappeningsPort } from '../../session/happenings.js';
import { sizeWords } from '../../session/inbox.js';
import { givenThread, stoppedThread } from './activity.js';
import { BROKER_MAIN_CHAT } from './chat.js';
import { FEED_PAGE, postOf } from './feed.js';
import { IDEAS_PAGE } from './ideas.js';
import type { ActivityEvent, ChatMessage, FeedPost, FileOutEnded, ScheduleNotice, ScheduleSummary } from './protocol/generated.js';
import { jobOf } from './schedules.js';
import { count } from './text.js';
/** The most the page is given of what came as an event: the oldest go first. */
export const MAX_KEPT = 200;
const KEY = 'hatchling-notifications-shown';
/** What a run's schedule is called once it's gone, as one that ran once is. */
const UNNAMED = 'It isn’t in your list any more, so its name isn’t known.';
/** Why a file didn't reach the owner; one that did is the Library's to list. */
const NOT_GIVEN: Readonly<Record<Exclude<FileOutEnded, 'offered'>, string>> = {
    withheld: 'It held a secret Hatchling keeps, so it wasn’t given to you.',
    unchecked: 'Hatchling couldn’t check it for secrets, so it wasn’t given to you.',
    refused: 'Hatchling didn’t give it, and told the agent why.',
};
/** Where it's all read from: what the app already has. */
export interface HappeningSources {
    files(): AgentFilesState;
    feed(): FeedState;
    /** The Feed page's posts, as the broker keeps them. */
    posts(): readonly FeedPost[];
    summaries(): readonly ScheduleSummary[];
}
/** A schedule, as it was last listed. */
interface Known {
    readonly name: string;
    readonly channel: string;
}
/** What came of a kind more than once in a day, on the owner's calendar: one line, with the last time and how many. */
interface Often {
    readonly at: string;
    readonly times: number;
}
interface Ended extends Often {
    readonly schedule: string;
    readonly failed: boolean;
}
interface HeldBack extends Often {
    /** The last one's record in Activity. */
    readonly record: string;
}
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
    readonly #ended = new Map<string, Ended>();
    readonly #heldBack = new Map<string, HeldBack>();
    readonly #kept = new Map<string, Happening>();
    /** The newest the owner was shown, and what it was as they opened the page. */
    #shown = remembered();
    #since = this.#shown;
    constructor(sources: HappeningSources) {
        this.#sources = sources;
    }
    /** A scheduled run ended. One that only started says nothing yet, and a post that was written is its own line. */
    scheduled(notice: ScheduleNotice, at: string): void {
        this.#learn();
        if (notice.outcome === 'completed' || notice.outcome === 'failed')
            this.#again(this.#ended, `${notice.outcome}:${notice.schedule_id}`, at, times => ({ schedule: notice.schedule_id, at, times, failed: notice.outcome === 'failed' }));
    }
    activity(event: ActivityEvent): void {
        if (event.event === 'run_interrupted')
            this.#note({ id: event.event_id, at: event.ts, kind: 'stopped', title: 'An answer was cut short', detail: 'Hatchling stopped before it was done. Nothing was run again.', opens: { page: 'activity', item: stoppedThread(event.event_id) } });
        if (event.event === 'run_summary' && !event.chat && event.model_calls_refused > 0)
            this.#again(this.#heldBack, 'held-back', event.ts, times => ({ at: event.ts, times, record: event.event_id }));
        if (event.event === 'file_out' && event.ended !== 'offered')
            this.#note({ id: event.event_id, at: event.ts, kind: 'unfinished', title: 'A file didn’t reach you', detail: NOT_GIVEN[event.ended], opens: { page: 'activity', item: givenThread(event.run_id) } });
    }
    /** An answer that stopped at a limit: what was asked may not be done. */
    chat(message: ChatMessage, at: string): void {
        if (message.out_of_steps === true && message.chat_id === BROKER_MAIN_CHAT)
            this.#note({ id: message.message_id, at, kind: 'stopped', title: 'An answer stopped at a limit', detail: 'What you asked may not be finished.', opens: { page: 'chat', item: message.message_id } });
    }
    items(): readonly Happening[] {
        this.#learn();
        return [...this.#kept.values(), ...this.#runs(), ...this.#limited(), ...this.#files(), ...this.#posts()]
            .filter(item => Number.isFinite(Date.parse(item.at)))
            .sort((a, b) => Date.parse(b.at) - Date.parse(a.at));
    }
    missing(): readonly string[] {
        return [
            ...(this.#sources.files().kind === 'failed' ? ['the files the agent gave you'] : []),
            ...(this.#sources.feed().kind === 'failed' ? ['your feed'] : []),
        ];
    }
    read(): boolean {
        return this.#sources.files().kind !== 'unread' && this.#sources.feed().kind !== 'unread';
    }
    opened(): void {
        this.#since = this.#shown;
    }
    isNew(item: Happening): boolean {
        return this.#since !== null && Date.parse(item.at) > this.#since;
    }
    shown(): void {
        // Until every list is in, something older that comes with the next would be taken for seen.
        if (!this.read())
            return;
        const [newest] = this.items();
        const at = Math.max(this.#shown ?? 0, newest === undefined ? 0 : Date.parse(newest.at));
        if (at === this.#shown)
            return;
        this.#shown = at;
        remember(at);
    }
    waiting(): boolean {
        const shown = this.#shown;
        return shown !== null && this.items().some(item => Date.parse(item.at) > shown);
    }
    #learn(): void {
        for (const summary of this.#sources.summaries())
            this.#known.set(summary.id, { name: jobOf(summary).title, channel: summary.channel });
    }
    #note(happening: Happening): void {
        this.#keep(this.#kept, happening.id, happening);
    }
    /** One more of what `kind` says today. A replay says only what was said before, no later than the last. */
    #again<Value extends Often>(kept: Map<string, Value>, kind: string, at: string, one: (times: number) => Value): void {
        const id = `${kind}:${new Date(at).toDateString()}`;
        const last = kept.get(id);
        if (last === undefined || Date.parse(at) > Date.parse(last.at))
            this.#keep(kept, id, one((last?.times ?? 0) + 1));
    }
    /** Keeps `value`, once however often a replay says it, and no more than there's room for. */
    #keep<Value>(kept: Map<string, Value>, id: string, value: Value): void {
        kept.set(id, value);
        const [oldest] = kept.keys();
        if (kept.size > MAX_KEPT && oldest !== undefined)
            kept.delete(oldest);
    }
    #runs(): Happening[] {
        return [...this.#ended].flatMap(([id, { schedule, at, failed, times }]) => {
            const known = this.#known.get(schedule);
            if (!failed && known?.channel === FEED_PAGE)
                return [];
            return [{
                    id,
                    at,
                    kind: failed ? 'unfinished' : 'ran',
                    title: `${failed ? 'Scheduled work didn’t finish' : 'Scheduled work ran'}${times === 1 ? '' : `, ${times} times`}`,
                    detail: known?.name ?? UNNAMED,
                    // What a failed run left is kept with the schedules.
                    opens: failed ? { page: 'schedule', item: '' } : placeOf(known?.channel ?? BROKER_MAIN_CHAT),
                } satisfies Happening];
        });
    }
    #limited(): Happening[] {
        return [...this.#heldBack].map(([id, { at, record, times }]) => ({ id, at, kind: 'stopped', title: 'Background work was held back', detail: `Hatchling held back calls to the model${times === 1 ? '' : ` in ${times} runs`}: a limit was reached, or couldn’t be read.`, opens: { page: 'activity', item: record } }));
    }
    #files(): Happening[] {
        const state = this.#sources.files();
        if (state.kind !== 'read')
            return [];
        const given = (id: string, at: string, title: string, detail: string): Happening => ({ id: `given:${id}`, at, kind: 'file', title, detail, opens: { page: 'library', item: id } });
        return [
            ...state.files.map(file => given(file.id, file.keptAt, 'The agent gave you a file', `${file.name} · ${sizeWords(file.bytes)}`)),
            ...state.folders.map(folder => given(folder.id, folder.keptAt, 'The agent gave you a folder', `${folder.name} · ${count(folder.files, 'file', 'files')}, ${sizeWords(folder.bytes)}`)),
        ];
    }
    #posts(): Happening[] {
        return this.#sources.posts().map(post => ({ id: `post:${post.post_id}`, at: post.written_at, kind: 'post', title: 'A new post in your feed', detail: postOf(post).title, opens: { page: 'feed', item: post.post_id } }));
    }
}
