// The sites the owner blocked for good (WO-077), as the broker keeps them:
// what a site's card can offer to block, and what Permissions lists. Blocking
// and unblocking are the owner's own commands (`permission.website`).
/** Each covers its host, every name under it, and every port. */
export interface BlockedSite {
    readonly host: string;
    readonly blockedAt: string;
}
/** `off`: there's no place to keep a list. `unreadable`: it can't be read, and every site is refused until it can. */
export type BlockedSites = {
    readonly kind: 'loading' | 'off' | 'unreadable';
} | {
    readonly kind: 'read';
    readonly sites: readonly BlockedSite[];
};
export interface BlockedSitesPort {
    blocked(): BlockedSites;
    /** Asks the broker for the list again. */
    refresh(): Promise<void>;
}
