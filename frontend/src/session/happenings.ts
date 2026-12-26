// What happened while the owner was away, for the Notifications page: work that
// ran on its schedule or didn't finish, files the agent gave or couldn't, posts
// written, and answers that were cut short. Each is something the broker said,
// with its time, and names the place it's dealt with. Read only: nothing here
// decides or changes anything. Optional frontend capability: only a live install
// has it. NOT an addition to the frozen wire protocol.
/** Where a line leads: a page, and which of the things on it, when that's known. */
export type HappeningPlace = {
    readonly page: 'feed' | 'ideas' | 'library' | 'schedule';
    /** The post or file, by its id; empty for the page itself. */
    readonly item: string;
} | {
    readonly page: 'chat';
    /** The message, by its id; empty for the chat itself. */
    readonly item: string;
    /** The side chat it's in (WO-078): none is the main one. */
    readonly chat?: string;
} | {
    readonly page: 'activity';
    /** The record in Activity, by its id. */
    readonly item: string;
};
export interface Happening {
    readonly id: string;
    /** When, as RFC 3339: the broker's word. */
    readonly at: string;
    readonly kind: 'ran' | 'unfinished' | 'file' | 'post' | 'stopped';
    /** What happened, in the app's words. */
    readonly title: string;
    /** What it was about: untrusted text, shown inert. */
    readonly detail: string;
    readonly opens: HappeningPlace;
}
export interface HappeningsPort {
    /** What's known to have happened, the newest first. */
    items(): readonly Happening[];
    /** The lists some of it comes from that couldn't be read, in the page's words. */
    missing(): readonly string[];
    /** Whether every list it comes from was answered for, one that couldn't be read included. */
    read(): boolean;
    /** The owner opened the page: what's new is told from what they were last shown before now. */
    opened(): void;
    /** Whether `item` came after what the owner was last shown. Not said of anything until this browser has a last time to go by. */
    isNew(item: Happening): boolean;
    /** What's listed now was shown to the owner: this browser remembers it, if it remembers anything. Nothing is while a list is missing. */
    shown(): void;
    /** What this browser keeps was changed, maybe by another tab that showed the owner this: whether anything here changes by it. */
    shownElsewhere(): boolean;
    /** Whether something came since the owner was last shown this. */
    waiting(): boolean;
}
