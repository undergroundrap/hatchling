import type { Unapplied } from './choice.js';
/** Nested settings stay in the same modal; Back restores the previous pane and scroll, and puts the keyboard on what opened it when that has an `id`. */
export interface SettingsNavigation {
    detail: string;
    id: string;
    /** What's chosen and not applied yet: Settings keeps it until it closes. */
    readonly unapplied: Unapplied;
    open(detail: string, id?: string): void;
    back(): void;
    refresh(): void;
}
