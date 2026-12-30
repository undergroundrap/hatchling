import type { AppState, DeepReadonly, IconName } from '../../protocol/models.js';
import type { MessagesStanding } from '../chat/delivery.js';
export interface SearchResult {
    id: string;
    kind: 'chat' | 'artifact' | 'goal' | 'memory' | 'given' | 'inbox';
    title: string;
    preview: string;
    /** The message of a chat that has the words. */
    message?: string;
    time: string;
    icon: IconName;
}
/** What a chat with no message here says for one, by where its messages stand: that there are none, only once they were read. */
const NO_MESSAGE: Readonly<Record<MessagesStanding, string>> = { read: 'No messages yet', loading: 'Its messages are still loading', away: 'Its messages aren’t here yet', failed: 'Its messages couldn’t be read' };
/** Pure selector: deterministic recents, transcript search, and every workspace result. The Library's `files` are found by name, and `standing` says where a chat's messages stand. */
export function searchWorkspace(state: DeepReadonly<AppState>, input: string, recentIds: readonly string[] = ['reference', 'chat-0', 'main', 'chat-1', 'chat-2', 'chat-3'], files: readonly SearchResult[] = [], standing: (chatId: string) => MessagesStanding = () => 'read'): SearchResult[] {
    const query = input.trim().toLocaleLowerCase();
    const results: SearchResult[] = [];
    const chats = query ? state.chats.filter((chat) => !chat.archived) : recentIds.flatMap((id) => state.chats.filter((chat) => chat.id === id && !chat.archived));
    for (const chat of chats) {
        const messages = state.messages.filter((message) => message.chatId === chat.id && 'text' in message);
        const title = chat.id === 'main' ? 'Main chat' : chat.title;
        const titleMatch = title.toLocaleLowerCase().includes(query);
        const found = query ? messages.findLast((item) => 'text' in item && item.text.toLocaleLowerCase().includes(query)) : undefined;
        if (query && !titleMatch && !found)
            continue;
        const message = found ?? messages.findLast((item) => item.kind === 'text') ?? messages.at(-1);
        results.push({ id: chat.id, kind: 'chat', title, preview: message && 'text' in message ? message.text.replace(/\*\*|`/g, '').replace(/\s+/g, ' ') : NO_MESSAGE[standing(chat.id)], time: message?.time ?? '', icon: 'chat', ...(found ? { message: found.id } : {}) });
    }
    if (!query)
        return results;
    for (const item of state.artifacts)
        if (!item.trashUntil && `${item.title} ${item.content}`.toLocaleLowerCase().includes(query))
            results.push({ id: item.id, kind: 'artifact', title: item.title, preview: item.description, time: item.format, icon: 'file' });
    results.push(...files.filter((file) => file.title.toLocaleLowerCase().includes(query)));
    for (const item of state.goals)
        if (`${item.title} ${item.description}`.toLocaleLowerCase().includes(query))
            results.push({ id: item.id, kind: 'goal', title: item.title, preview: item.pulse, time: 'Goal', icon: 'goal' });
    for (const item of state.memory)
        if (`${item.title} ${item.body}`.toLocaleLowerCase().includes(query))
            results.push({ id: item.id, kind: 'memory', title: item.title, preview: item.body.replace(/[^\S\uFEFF]+/gu, ' '), time: 'Memory', icon: 'memory' });
    return results;
}
/** The most results listed at once, and how many of each kind come before the rest of another. */
const MOST = 40;
const OF_EACH = 5;
/**
 * The results of `found` that are listed, in its order: every kind has room
 * for its first few, so a long list of files never hides a goal, and the rest
 * goes to those that come first. The one `chosen` stays listed while it's
 * found, in the place of the last of its kind. `more`: some were left out.
 */
export function listedResults(found: readonly SearchResult[], chosen?: SearchResult): {
    readonly listed: SearchResult[];
    readonly more: boolean;
} {
    const kinds = new Map<SearchResult['kind'], SearchResult[]>();
    for (const item of found) {
        const items = kinds.get(item.kind);
        if (items)
            items.push(item);
        else
            kinds.set(item.kind, [item]);
    }
    let room = MOST - [...kinds.values()].reduce((all, items) => all + Math.min(items.length, OF_EACH), 0);
    const listed = new Set<SearchResult>();
    for (const items of kinds.values()) {
        const extra = Math.max(0, Math.min(room, items.length - OF_EACH));
        room -= extra;
        const first = items.slice(0, OF_EACH + extra);
        const kept = chosen === undefined ? undefined : items.find((item) => sameResult(item, chosen));
        if (kept !== undefined && !first.includes(kept))
            first.splice(-1, 1, kept);
        for (const item of first)
            listed.add(item);
    }
    return { listed: found.filter((item) => listed.has(item)), more: listed.size < found.length };
}
/** Whether both are the one thing, however its words have changed. */
function sameResult(one: SearchResult, other: SearchResult): boolean {
    return resultKey(one) === resultKey(other);
}
/** What a result is known by while the search is open. */
export function resultKey(item: SearchResult): string {
    return `${item.kind}:${item.id}`;
}
/**
 * What the search looks through, by the name it's said by: whether
 * Hatchling's list of it was read on this connection, or `part` where nothing
 * says it was read whole; whether any of it is here to be looked through; and
 * whether some that's kept can't be read, so it isn't in the list (#1571).
 */
export interface SearchedList {
    readonly name: string;
    readonly read: boolean | 'part';
    readonly some: boolean;
    readonly damaged?: boolean;
}
/**
 * What the search says under its results: that some were left out; and which
 * lists it couldn't look through, or looked through only as last read. A list
 * read in part is named when another is, or when nothing was found, so
 * neither ever says all of it was searched. Empty when there's nothing to say.
 */
export function searchedWords(lists: readonly SearchedList[], { found, more }: {
    readonly found: boolean;
    readonly more: boolean;
}): string {
    const names = (which: (list: SearchedList) => boolean): string => named(lists.filter(which).map((list) => list.name));
    const missing = names((list) => !list.read && !list.some);
    const older = names((list) => !list.read && list.some);
    const damaged = names((list) => list.damaged === true);
    const part = !found || missing || older ? names((list) => list.read === 'part') : '';
    return [
        ...(more ? ['Not every result is listed. Add a word to find the others.'] : []),
        ...(missing ? [`Not searched, as Hatchling hasn’t listed them: ${missing}.`] : []),
        ...(older ? [`Searched as last read, so newer ones may be missing: ${older}.`] : []),
        ...(damaged ? [`Some of ${damaged} can’t be read, so it wasn’t searched.`] : []),
        ...(part ? [`Searched only as far as Hatchling has sent them: ${part}.`] : []),
    ].join(' ');
}
/** `names` as a sentence lists them. */
function named(names: readonly string[]): string {
    return names.length < 2 ? names.join('') : `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`;
}
