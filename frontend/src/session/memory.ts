// What the Memory page says of each kept memory beyond its words (WO-048):
// where it came from, what kind of thing it is, why and when it applies,
// whether it's known not to be so, what it replaced, when it was last
// confirmed, and whether the owner is asked if it's still so. Confirming is
// never a Command: only the owner's own click on the page does it.
import type { ReadRefusal } from './refusal.js';
import type { CommandResult, MemoryEntry } from '../protocol/models.js';
/** A kind of memory Hatchling records. */
export type MemoryKind = 'owner' | 'guidance' | 'work' | 'pointer';
/** Each kind of memory, as the page names it, in the page's order. */
export const MEMORY_KINDS: readonly {
    readonly id: MemoryKind;
    readonly label: string;
}[] = [
    { id: 'owner', label: 'About you' },
    { id: 'guidance', label: 'How you want it to work' },
    { id: 'work', label: 'About your work' },
    { id: 'pointer', label: 'Where something is' },
];
/** One kept memory's details, as the page shows them. */
export interface MemoryDetail {
    /** Whether Hatchling recorded how it was kept: one from before it did can't be given a kind on its own. */
    readonly recorded: boolean;
    /** What kind of thing it is, in the page's words. */
    readonly kind: string | null;
    readonly why: string | null;
    readonly howToApply: string | null;
    /** What it's about, in one line, as the agent described it for recall (#1107). */
    readonly description: string | null;
    /** Whether it records something known not to be so. */
    readonly absence: boolean;
    /** Where it came from, in the page's words. */
    readonly origin: string;
    /** When the owner last confirmed it, in the page's words. */
    readonly confirmed: string | null;
    /** Whether the owner is asked now if it's still so. */
    readonly due: boolean;
    /** The words of the memory it replaced. */
    readonly replaces: string | null;
    /** The id of the wish it took the place of, while that one can be brought back (WO-081): its words are in `replaces`. */
    readonly bringsBack: string | null;
    /** Whether Hatchling kept it automatically, from what the owner said, without their approval (WO-057). */
    readonly automatic: boolean;
    /** Whether the memory loop kept it or changed it (WO-058). */
    readonly byLoop: boolean;
    /** The words of the duplicates the memory loop merged into it, and of those it corrects beside the one in `replaces` (#1569). */
    readonly merged: readonly string[];
    /**
     * The words of what those it replaced or merged had replaced or merged
     * in turn, back to the first (#1153), the nearest first.
     */
    readonly earlier: readonly string[];
    /**
     * Why the memory loop asked whether it's still so, as its model gave it
     * (#857): with `due`, the loop asked, not the owner. Null when the owner
     * agreed the day.
     */
    readonly loopAsked: string | null;
}
/** Something the owner said that the memory loop left out (WO-081). */
export interface LoopLeftView {
    /** Why, in the page's words. */
    readonly why: string;
    /** The day they said it: null when that isn't known. */
    readonly day: string | null;
    /** Which of their messages it is: null when it isn't kept. */
    readonly message: string | null;
    /** What that message says, once they asked to see it: null before. */
    readonly words: string | null;
}
/**
 * What the memory loop last did, and whether it runs (WO-058), as last read:
 * not yet, read, couldn't be, or no memory on this install.
 */
export type MemoryLoopView = {
    readonly kind: 'unread' | 'failed' | 'off';
} | {
    readonly kind: 'read';
    /** Whether it runs: the owner's switch. */
    readonly on: boolean;
    /** What it last did, in the page's words. */
    readonly said: string;
    /** That its last try came to nothing, when, why and when it's tried again (#1539), in the page's words: null when it didn't. */
    readonly nothing: string | null;
    /**
     * The owner's messages it hasn't read because they went to another model
     * server than the one in use (#806), in the page's words: null when none.
     */
    readonly elsewhere: string | null;
    /** What it left out, the newest first (WO-081). */
    readonly left: readonly LoopLeftView[];
    /**
     * Whether it may give the model server in use any message: offered once
     * some wait, and while it's on. Null otherwise.
     */
    readonly reads: {
        /** The server, as Hatchling names it. */
        readonly server: string;
        /** The server, as the page names it. */
        readonly name: string;
        readonly on: boolean;
    } | null;
};
/**
 * Whether what the agent asks to remember is kept at once, as last read
 * (WO-057): not yet, kept at once, asked first, or no memory on this install.
 */
export type MemoryModeView = 'unread' | 'automatic' | 'ask' | 'off';
/**
 * Whether what's kept was read, as last asked (#835): not yet, read,
 * couldn't be read, or no memory on this install. A page says only what
 * was read: an empty list it couldn't read isn't "nothing kept".
 */
export type MemoryListView = 'unread' | 'read' | 'failed' | 'off';
/**
 * The owner's memory as one Markdown document (WO-059), as last read: not
 * yet, read, couldn't be, or no memory on this install.
 */
export type MemoryDocumentView = {
    readonly kind: 'unread' | 'failed' | 'off' | 'too_long';
} | {
    readonly kind: 'read';
    /** The document as Hatchling made it: each bullet ends with its memory's reference. */
    readonly text: string;
    /** Which memories it was made from. */
    readonly version: string;
};
/**
 * The MEMORY file made from the list, for one too long to come as one document
 * (#1602). Only to read: a memory corrected between two pages of the list may
 * be missing from it, and a save forgets what its text lacks. So it has no
 * version, without which nothing can be saved, and `kind` is none a save is
 * made from.
 */
export type MemoryReading = {
    readonly kind: 'failed' | 'off';
} | {
    readonly kind: 'read_only';
    /** As the document is written: each bullet ends with its memory's reference. */
    readonly text: string;
    /** How many of what's kept it leaves out because they can't be read. */
    readonly unreadable: number;
};
/** What a save of the MEMORY file came to (WO-059 slice 2). */
export type MemorySave = {
    /** Unconfirmed: what it would do. Nothing changed. */
    readonly kind: 'would';
    readonly kept: number;
    readonly changed: number;
    readonly forgotten: number;
} | {
    /** Applied: the document as it now is. */
    readonly kind: 'saved';
    readonly kept: number;
    readonly changed: number;
    readonly forgotten: number;
    readonly text: string;
    readonly version: string;
    /** What became of the owner's messages that say what it forgot (WO-081), in the page's words: none when nothing did. */
    readonly messages?: string;
} | {
    /** The memories aren't what the version saved from says: nothing is applied, or, of a confirmed save that failed part way, only the changes before that. The document as it now is. */
    readonly kind: 'changed_since';
    readonly text: string;
    readonly version: string;
} | {
    /** Not applied, nor anything: the bullet it's about (0 for another line), and why. */
    readonly kind: 'not_saved';
    readonly bullet: number;
    readonly reason: string;
} | {
    /** No answer, or another: nothing is known to be saved. */
    readonly kind: 'failed';
    readonly message: string;
    /** Hatchling answered, that it couldn't: nothing is still on its way. */
    readonly answered?: true;
    /** It answered, and the answer was too long to send: a confirmed save may have been made, whole or in part. */
    readonly tooLong?: true;
};
/** What a save would do, in the page's words: "Keep 1, change 2, forget 1". */
export function saveSaid(save: {
    readonly kept: number;
    readonly changed: number;
    readonly forgotten: number;
}): string {
    const parts = [[save.kept, 'keep'], [save.changed, 'change'], [save.forgotten, 'forget']] as const;
    const said = parts.filter(([n]) => n > 0).map(([n, verb]) => `${verb} ${n}`).join(', ');
    return said === '' ? 'Nothing to change' : `${said.charAt(0).toUpperCase()}${said.slice(1)}`;
}
/** A bullet's reference to its memory, as the document ends each bullet with it. */
const REFERENCE = / ?<!-- m:[a-z]+\/[A-Za-z0-9_-]{1,128} -->(?=\n|$)/gu;
/** What the document says, read or downloaded, while nothing is kept. */
export const NOTHING_KEPT = 'Nothing kept yet.';
/**
 * The document as the owner reads it and downloads it: without the
 * references that say which memory each bullet is (WO-059). Nothing kept,
 * it says so, but not while `unreadable` memories can't be read: they're kept.
 */
export function readable(text: string, unreadable = 0): string {
    const shown = text.replace(REFERENCE, '');
    return shown.trim() === '# Memory' ? `${shown.trimEnd()}\n\n${unreadable > 0 ? NONE_READABLE : NOTHING_KEPT}\n` : shown;
}
/** What's said in place of "nothing kept" where nothing is shown, and some that's kept can't be read. */
export const NONE_READABLE = 'There’s nothing to show here, but some of what’s kept can’t be read.';
/** That `count` memories can't be read (#1571), wherever the others are shown. Null when all can be. An older version of another, or a run's own note, that no list shows is counted too. */
export function unreadableSaid(count: number): string | null {
    if (count === 0)
        return null;
    return count === 1
        ? '1 memory can’t be read, so it isn’t shown here or given to the agent. It may be an older version of another.'
        : `${count} memories can’t be read, so they aren’t shown here or given to the agent. Some may be older versions of others.`;
}
/** `text` as the broker trims it: Rust's `trim`, which takes every White_Space character and no other. */
export function trimmed(text: string): string {
    return text.replace(/^\p{White_Space}+/u, '').replace(/(?<!\p{White_Space})\p{White_Space}+$/u, '');
}
/**
 * What two memories of the same words have in common, however they're
 * spaced, case and all: the broker keeps one of them (`same_words` in
 * memory_keep.rs, Rust's `split_whitespace`).
 */
export function sameWordsKey(words: string): string {
    return trimmed(words).split(/\p{White_Space}+/u).join(' ');
}
/** One memory of the document: its whole words, and its id, null where its bullet names none. */
export interface DocumentBullet {
    readonly id: string | null;
    readonly words: string;
}
/** How a bullet's first line starts. One of nothing else has its words on the lines after it. */
const BULLET = /^(?:[-*•] |[-*]$)/u;
/**
 * The document `text` in parts, each bullet one of them, which its lines
 * joined make again. An empty line doesn't end a bullet that goes on after it,
 * unless its reference has been read, as the broker has it (`blank` in
 * memory_document.rs). One that's indented is a memory's own, whatever it says.
 */
function partsOf(text: string): readonly string[] {
    const parts: string[][] = [[]];
    let open = false;
    let empty: string[] = [];
    for (const line of text.split('\n')) {
        const last = parts.at(-1) ?? [];
        const isEmpty = trimmed(line) === '';
        if (open && isEmpty && (line.startsWith('  ') || !last.some(said => said.includes('<!-- m:')))) {
            empty.push(line);
            continue;
        }
        if (open && !isEmpty && line.startsWith('  '))
            last.push(...empty, line);
        else {
            const starts = BULLET.test(line);
            if (open)
                parts.push(empty);
            if (starts)
                parts.push([line]);
            else
                parts.at(-1)?.push(line);
            open = starts;
        }
        empty = [];
    }
    return [...parts, empty].filter(lines => lines.length > 0).map(lines => lines.join('\n'));
}
/**
 * The document's bullets, in order. A bullet's lines after its first are
 * indented two spaces, which aren't its words, and its reference is the last
 * thing in it: whatever a memory's own words say is before it, and names
 * nothing.
 */
export function documentBullets(text: string): readonly DocumentBullet[] {
    return partsOf(text).filter(part => BULLET.test(part.split('\n', 1).join(''))).map((part) => {
        const bullet = trimmed(part.slice(1).split('\n').map((line, at) => at === 0 ? line : line.startsWith('  ') ? line.slice(2) : '').join('\n'));
        const reference = /<!-- m:([a-z]+\/[A-Za-z0-9_-]{1,128}) -->$/u.exec(bullet);
        return { id: reference?.[1] ?? null, words: trimmed(bullet.slice(0, reference?.index)) };
    });
}
/** The document `text` without the bullet of the memory `id`: every other line as it was. */
export function withoutBullet(text: string, id: string): string {
    return partsOf(text).filter(part => !documentBullets(part).some(bullet => bullet.id === id)).join('\n');
}
/** A bullet of `words`, as the document writes it: the memory `id`'s, or a new one's when null. */
function bulletOf(words: string, id: string | null): string {
    return `- ${words.replaceAll('\n', '\n  ')}${id === null ? '' : ` <!-- m:${id} -->`}`;
}
/** The document `text` with a bullet of `words` added at its end, under the heading `kind`: the memory `id`'s, or a new one's when null. */
export function withBullet(text: string, kind: string, words: string, id: string | null): string {
    return `${text.trimEnd()}\n\n## ${kind}\n\n${bulletOf(words, id)}\n`;
}
/** A bullet with the heading it's under, and all it says as one. */
interface Filed extends DocumentBullet {
    readonly heading: string;
    readonly said: string;
}
/** The document `text` in parts, as `partsOf`, and the bullet each one is, null for what's between them. */
function filed(text: string): readonly {
    readonly part: string;
    readonly bullet: Filed | null;
}[] {
    let heading = '';
    return partsOf(text).map((part) => {
        const [bullet] = documentBullets(part);
        if (bullet !== undefined)
            return { part, bullet: { ...bullet, heading, said: JSON.stringify([bullet.id, heading, bullet.words]) } };
        heading = trimmed(part.split('\n').findLast(line => line.startsWith('## '))?.slice(3) ?? heading);
        return { part, bullet: null };
    });
}
const bulletsOf = (parts: ReturnType<typeof filed>): readonly Filed[] => parts.flatMap(({ bullet }) => bullet ?? []);
/** An edit of the document, brought up to the document as it is now. */
export interface BroughtUp {
    readonly text: string;
    /** The bullets that came in, each new or changed since, under their headings; and those taken out, which aren't in the document any more. */
    readonly came: string;
    readonly gone: string;
    /** The edit's own bullets of such a memory that the owner had changed or moved, which stay in it. */
    readonly stays: string;
}
/**
 * The owner's `edit` of the document `before`, made one of the document `now`
 * (#1606): a save forgets what its text lacks, so what came in since is put at
 * its end, for them to see. A bullet they left as it was goes when it isn't so
 * any more, with its reference or without: kept as new, it would be back. What
 * they wrote, moved or took out stays as they have it.
 */
export function broughtUp(edit: string, before: string, now: string): BroughtUp {
    const [was, is] = [bulletsOf(filed(before)), bulletsOf(filed(now))];
    const isIn = (all: readonly Filed[], { said }: Filed): boolean => all.some(each => each.said === said);
    const names = (all: readonly Filed[], id: string | null): boolean => all.some(each => each.id === id);
    const isSame = (one: DocumentBullet, other: DocumentBullet): boolean => sameWordsKey(one.words) === sameWordsKey(other.words);
    const went = was.filter(bullet => !isIn(is, bullet));
    // A bullet whose reference was deleted is still that memory's while it says the same, unless another one says it.
    const isOf = (own: Filed, bullet: Filed): boolean => own.id === bullet.id || (own.id === null && isSame(own, bullet) && !is.some(each => each.id !== bullet.id && isSame(each, own)));
    const isLeft = (own: Filed, bullet: Filed): boolean => isOf(own, bullet) && own.heading === bullet.heading && own.words === bullet.words;
    const all = filed(edit);
    const gone = went.filter(bullet => bulletsOf(all).some(own => isLeft(own, bullet)));
    let mine = all.filter(({ bullet }) => bullet === null || !gone.some(each => isLeft(bullet, each)));
    const came = is.filter((bullet) => {
        if (isIn(was, bullet) || (names(was, bullet.id) && (!names(gone, bullet.id) || names(bulletsOf(mine), bullet.id))))
            return false;
        // The owner's own words, kept by a save that was made in part or whose answer was lost: that bullet is this memory's.
        const isTheirs = (own: Filed | null): own is Filed => own !== null && !names(is, own.id) && isSame(own, bullet);
        const isAdded = !bulletsOf(mine).some(isTheirs);
        mine = mine.map(each => isTheirs(each.bullet) ? { part: bulletOf(each.bullet.words, bullet.id), bullet: { ...each.bullet, id: bullet.id } } : each);
        return isAdded;
    });
    const stays = bulletsOf(mine).filter(own => !names(is, own.id) && went.some(bullet => !names(is, bullet.id) && isOf(own, bullet)));
    const added = (to: string, bullets: readonly Filed[]): string => bullets.reduce((text, { heading, words, id }, at) => bullets[at - 1]?.heading === heading ? `${text}${bulletOf(words, id)}\n` : withBullet(text, heading, words, id), to);
    return { text: added(mine.map(({ part }) => part).join('\n'), came), came: added('', came), gone: added('', gone.filter(({ id }) => !names(is, id))), stays: added('', stays) };
}
/** The memory each bullet of the document is, in order, by its id: null for one that names none. */
export function bulletIds(text: string): readonly (string | null)[] {
    return documentBullets(text).map(bullet => bullet.id);
}
/** One source's share of the owner's memory, as the map shows it (WO-062). */
export interface MemorySourceShare {
    /** Where it came from, in the page's words. */
    readonly label: string;
    readonly items: number;
    /** Its share of everything kept, from 0 to 1, by count. */
    readonly share: number;
}
/** One of the store's scopes, as the map lists it. */
export interface MemoryScopeRow {
    readonly label: string;
    readonly items: number;
    /** Its words' size, in the page's words. */
    readonly size: string;
    /** When one was last given to a run, in the page's words. */
    readonly lastUsed: string;
    /** When one last changed, in the page's words. */
    readonly lastChanged: string;
}
/** The memory map (WO-062), as last read: not yet, couldn't be, none kept on this install, or the owner's memory measured. */
export type MemoryUsageView = {
    readonly kind: 'unread' | 'failed' | 'off';
} | {
    readonly kind: 'read';
    readonly items: number;
    /** Its words' size, in the page's words. */
    readonly size: string;
    /** By where it came from, the most first. */
    readonly sources: readonly MemorySourceShare[];
    readonly scopes: readonly MemoryScopeRow[];
    /** How much of it the agent can be shown at once, and how much goes unused, in one or two sentences. */
    readonly health: string;
    /** The MEMORY file against its limits, in the page's words. */
    readonly file: string;
    /** How many more are kept that can't be read (#1571). */
    readonly unreadable: number;
};
/** A memory the agent forgot (WO-068), as the page shows it. */
export interface ForgottenEntry {
    /** What restores it. */
    readonly id: string;
    readonly body: string;
    /** When it was forgotten, and until when it may be restored, in the page's words. */
    readonly date: string;
}
/** What the agent forgot in the last 30 days (WO-068), as last read: not yet, couldn't be, none kept on this install, or read. */
export type MemoryForgottenView = {
    readonly kind: 'unread' | 'failed' | 'off';
} | {
    readonly kind: 'read';
    readonly entries: readonly ForgottenEntry[];
};
/** What a side chat keeps for itself (WO-082), as it was read: what's kept and what the agent forgot, the newest first of each; or why not. */
export type ChatMemoryView = {
    readonly kind: 'failed' | 'off';
} | {
    readonly kind: 'read';
    readonly entries: readonly MemoryEntry[];
    readonly forgotten: readonly ForgottenEntry[];
    /** How many more it keeps that can't be read (#1571). */
    readonly unreadable: number;
};
export interface MemoryDetailsPort {
    /** The side chats that keep something of their own, by id: never what. */
    inChats(): readonly string[];
    /** Reads what the side chat `chatId` keeps for itself, now. */
    ofChat(chatId: string): Promise<ChatMemoryView>;
    /** The details of the kept memory `id`, when it's listed. */
    of(id: string): MemoryDetail | undefined;
    /** Say the kept memory `id` is still so. */
    confirm(id: string): Promise<CommandResult>;
    /** Whether what the agent asks to remember is kept at once. */
    mode(): MemoryModeView;
    /** The owner's choice: kept at once, or asked first. Only their own click sets it. */
    setMode(automatic: boolean): Promise<CommandResult>;
    /** Whether what's kept was read. */
    listed(): MemoryListView;
    /** How many memories the list last read leaves out because they can't be read (#1571): they're kept. */
    unreadable?(): number;
    /** Why what was last asked was refused: none when it wasn't. */
    refused?(): ReadRefusal | null;
    /** Whether that list was read on this connection: not since it was lost, until it's read again. */
    fresh(): boolean;
    /**
     * The owner opened a page that says the mode or lists what's kept: when
     * connected, read them and the memory loop again, settled once read or
     * not. Background work keeps memories without the app being told.
     */
    opened(): Promise<void>;
    /**
     * Reads again how much is kept, and what the agent forgot: for a page that
     * shows them, as it opens, as the owner comes back to it, and now and
     * then while it stays. From then on both are read again once the app
     * changes a memory, or connects again.
     */
    measure(): Promise<void>;
    /** The owner asked to try again: read what's kept, the mode and the memory loop, now. */
    retry(): Promise<void>;
    /** What the memory loop last did, and whether it runs. */
    loop(): MemoryLoopView;
    /** The owner's switch for the memory loop: only their own click sets it. */
    setLoop(on: boolean): Promise<CommandResult>;
    /** Whether the memory loop may give `server` any message, or only those that went to it (#806): only the owner's own click sets it. */
    setLoopReads(server: string, on: boolean): Promise<CommandResult>;
    /** Show what the owner's message `id`, that the memory loop left something of out, says (WO-081). */
    showLeft(id: string): Promise<CommandResult>;
    /** Run the memory loop now (#846), not an hour after the last chat: only the owner's own click asks. How it `ended` is told once, in words, when it's no longer waited for: never of a press before the last, or once the loop is off. */
    runLoop(ended: (words: string) => void): Promise<CommandResult>;
    /** The owner's memory as one document (WO-059), as last read. */
    memoryDocument(): MemoryDocumentView;
    /** Read the owner's memory as one document, now: what it is once read, or why not. */
    readDocument(): Promise<MemoryDocumentView>;
    /** Read all of the owner's memory from the list, now, to show as the file it can't come as: every page of it, or why not. */
    readAll(): Promise<MemoryReading>;
    /** The day the newest memory was kept, in the page's words: none when nothing is, or it isn't read. */
    newest(): string | null;
    /** Save the owner's edit of the MEMORY file, made from `version`: unconfirmed, what it would do. Only their own click asks. */
    saveDocument(text: string, version: string, confirm: boolean): Promise<MemorySave>;
    /** The memory map (WO-062): read with the rest each time the page opens. */
    usage(): MemoryUsageView;
    /** What the agent forgot in the last 30 days (WO-068), the newest first: read with the rest each time the page opens. */
    forgotten(): MemoryForgottenView;
    /** Keep one the agent forgot again, as it was. Only the owner's own click asks. */
    restore(id: string): Promise<CommandResult>;
}
